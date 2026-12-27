"""Bounded offline discovery matrix and end-to-end collection test. No user profile."""
import argparse
from hashlib import sha256
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import re
import time
from subprocess import run
from tempfile import TemporaryDirectory
from threading import Thread
from urllib.parse import urlsplit

from fixture_policy import accept_fixture_policy
from smoke_patches import Session

ROOT = Path(__file__).resolve().parents[1]
DATA = bytes(range(251)) * 65536
DIGEST = sha256(DATA).hexdigest()
PAGES = {}
IDS = [p["id"] for p in json.loads((ROOT/"Plugins/extensions.json").read_bytes())]


def cases():
    for pack in IDS:
        rules = json.loads((ROOT/"Plugins"/pack/"1.0.0.json").read_bytes())
        for rule in rules:
            key = rule["attribute"]
            if key.startswith("adapter:"):
                continue
            path = "/resource/" + key.replace(":", "-")
            if key.startswith("json:"):
                field = key[5:]
                html = '<script type="application/json">' + json.dumps({
                    "items": [{field: path}, {field: path},
                              {field: "/no?access_token=secret"}, {"other": "/no"}]}) + '</script>'
            elif key.startswith("meta:"):
                html = f'<meta name="{key[5:]}" content="{path}">'
            elif key.startswith("link:"):
                html = f'<link rel="{key[5:]}" href="{path}">'
            else:
                html = f'<section {key}="{path}"></section>'
            yield html, {(path, rule["kind"])}
            yield html.replace(path, "/no?code=secret"), set()
    yield '<audio src="/intro.wav"></audio><video></video><script src="/player.js"></script>', {
        ("/intro.wav", "audio"), ("/lesson.mp4", "video")}
    yield '<script type="application/json">{"drm":true,"mp4Url":"/blocked"}</script>', set()
    yield '<div data-fullsize-url="javascript:alert(1)"></div>', set()
    yield '<base href="/files/"><div data-paper-pdf="notes/ch01"></div>', {("/files/notes/ch01","file")}


    # A page and its nested players must see the same enabled rules.
    PAGES["/embed/1"] = '<base href="/course/"><video data-stream-mp4="lesson/1"><track src="en.vtt"></video>'
    PAGES["/embed/2"] = '<script type="application/json">{"audioFileUrl":"/stream/podcast"}</script>'
    PAGES["/embed/3"] = '<iframe src="/embed/2"></iframe>'
    PAGES["/embed/4"] = '<video data-stream-mp4="/stream/new"></video>'
    yield '<iframe src="/embed/1"></iframe>', {("/course/lesson/1","video"), ("/course/en.vtt","file")}
    yield '<iframe src="/embed/3"></iframe>', {("/stream/podcast","audio")}
    yield '<a download href="/stream/new"></a><iframe src="/embed/4"></iframe>', {("/stream/new","video")}
    yield '<video data-sources=\'[{"src":"/film/1","type":"video/mp4"},{"src":"/film/2","type":"application/dash+xml"}]\'></video>', {("/film/1","video"),("/film/2","playlist")}
    yield '<audio data-player-config=\'{"sources":[{"src":"/sound/theme","type":"audio/mpeg"}]}\'></audio>', {("/sound/theme","audio")}
    yield '<section data-plyr-config=\'{"sources":[{"src":"/lesson.webm"}],"tracks":[{"kind":"captions","src":"/cc/en.vtt"},{"kind":"metadata","src":"/meta"}]}\'></section>', {("/lesson.webm","video"),("/cc/en.vtt","file")}
    yield '<video data-setup=\'{"sources":[{"src":"/clip.mp4"}],"tracks":[{"kind":"subtitles","file":"/sub/english"}]}\'></video>', {("/clip.mp4","video"),("/sub/english","file")}
    yield '<video data-sources=\'not-json\' src="/valid.webm"></video>', {("/valid.webm","video")}
    yield '<script type="application/ld+json; charset=utf-8">{"@type":"VideoObject","contentUrl":["/hd",{"@id":"/sd"}],"thumbnailUrl":["/poster.avif","/poster.jpg"],"embedUrl":"/player"}</script>', {("/hd","video"),("/sd","video"),("/poster.avif","image"),("/poster.jpg","image")}
    yield '<script type="application/ld+json">{"@graph":[{"@type":"AudioObject","encoding":[{"@type":"MediaObject","contentUrl":"/track","encodingFormat":"audio/mpeg"}]},{"@type":"DataDownload","contentUrl":[{"@id":"/data.csv"}]}]}</script>', {("/track","audio"),("/data.csv","file")}
    yield '<script type="application/json">{"videoFileUrl":["/high.mp4","/low.mp4",null,{"other":"/bad.mp4"}]}</script>', {("/high.mp4","video"),("/low.mp4","video")}
    for guard in ["drm","keySystem","licenseUrl","protectionData","isPrivate","requiresAuth"]:
        value = json.dumps({guard:True,"sources":[{"src":"/skip.mp4"}],"mp4Url":"/protected"})
        yield f"<script type='application/json'>{value}</script>", set()
    yield '<video data-sources=\'[{"src":"javascript:alert(1)"},{"src":"/login.mp4?access_token=test"}]\'></video>', set()
    yield '<video data-player-config=\'{"drm":true,"mp4Url":"/no"}\'></video>', set()
    yield '<script type="application/ld+json">{"@type":"VideoObject","contentUrl":"/login?code=test&state=x"}</script>', set()


    PAGES["/embed/lesson"] = '<base href="/course/"><video></video><script src="/setup.js"></script>'
    PAGES["/embed/gate"] = '<iframe src="/embed/lesson"></iframe>'
    PAGES["/embed/with-audio"] = '<audio src="/intro.wav"></audio><video></video><script src="/setup.js"></script>'
    yield '<iframe src="/embed/lesson"></iframe>', {("/course/film.mp4","video")}
    yield '<iframe src="/embed/gate"></iframe>', {("/course/film.mp4","video")}
    yield '<iframe src="/embed/with-audio"></iframe>', {("/intro.wav","audio"),("/embed/film.mp4","video")}
    yield '<iframe src="/embed/stream"></iframe>', {("/embed/stream","playlist")}
    yield '<iframe src="/embed/audio"></iframe>', {("/embed/audio","audio")}
    yield '<iframe src="/embed/document"></iframe>', set()
    yield '<iframe data-src="/lesson.mpd"></iframe>', {("/lesson.mpd","playlist")}
    yield '<iframe src="/video/no-fetch.mp4"></iframe>', {("/video/no-fetch.mp4","video")}
    yield '<video data-setup="{}" data-sources=\'[{"src":"/film.mp4"}]\'></video>', {("/film.mp4","video")}
    yield '<audio data-setup="not-json" data-player-config=\'{"audioFileUrl":"/tracks/final"}\'></audio>', {("/tracks/final","audio")}
    yield '<video-js data-src="/film/2" poster="/poster.webp"></video-js>', {("/film/2","video"),("/poster.webp","image")}
    yield '<amp-audio data-src="/track/3"></amp-audio>', {("/track/3","audio")}
    yield '<link rel="preload" as="image" imagesrcset="/small.jpg 400w, /large.jpg 1200w">', {("/small.jpg","image"),("/large.jpg","image")}
    yield '<picture><source data-src="/original.avif"></picture>', {("/original.avif","image")}
    yield '<script src="/setup.js"></script><a download href="/page/film.mp4">Film</a>', {("/page/film.mp4","video")}

    yield '<a download href="/stream/same">Film</a><video></video><script src="/player-type.js"></script>', {("/stream/same","video")}
    for number in range(3):
        PAGES[f"/embed/budget-{number}"] = f'<video></video><script src="/video-{number}.js"></script>'
    yield "".join(f'<iframe src="/embed/budget-{i}"></iframe>' for i in range(3)), {
        ("/video-0.mp4","video"),("/video-1.mp4","video")}
    yield """<video data-setup='{"drm":true}' data-sources='[{"src":"/skip.mp4"}]'></video>""", set()
    yield """<video data-setup='{"mp4Url":"/skip"}' data-player-config='{"isPrivate":true}'></video>""", set()

    # Cross product of distinct element types, attribute syntax and URL layouts.
    for tag in ("video","video-js","amp-video","mux-player","media-player","audio","amp-audio"):
        kind = "audio" if tag.endswith("audio") else "video"
        for attr in ("data-original","data-lazy-src","data-src"):
            for form in ("direct","child","relative","poster"):
                url = f"/stream/{tag}/{attr}/{form}"
                ref = ".." + url if form == "relative" else url
                html = (f'<{tag}><source {attr}="{ref}"></{tag}>' if form == "child"
                        else f'<{tag} {attr}="{ref}"></{tag}>')
                expected = {(url,kind)}
                if form == "poster":
                    if kind == "audio":
                        html = html.replace("></",'><track data-src="/words.vtt"></')
                        expected.add(("/words.vtt","file"))
                    else:
                        html = html.replace("></",' data-poster="/art.webp"></')
                        expected.add(("/art.webp","image"))
                yield html, expected

REQUESTS = []
class Server(BaseHTTPRequestHandler):
    def do_GET(self):
        path = urlsplit(self.path).path
        REQUESTS.append(path)
        start, end, status = 0, len(DATA)-1, 200
        if path == "/download.bin":
            content, kind = DATA, "application/octet-stream"
            if m := re.fullmatch(r"bytes=(\d+)-(\d*)",self.headers.get("Range","")):
                start, end, status = int(m[1]), int(m[2] or end), 206
                content = DATA[start:end+1]
        elif path == "/player.js":
            content, kind = b"player.src('/lesson.mp4');", "application/javascript"
        elif path == "/player-type.js":
            content, kind = b"videojs('film').src({src:'/stream/same',type:'video/mp4'});", "application/javascript"
        elif re.fullmatch(r"/video-[012]\.js",path):
            content, kind = f"player.src('{path[:-3]}.mp4');".encode(), "application/javascript"
        elif path == "/setup.js":
            content, kind = b"player.src('film.mp4');", "application/javascript"
        elif path in ("/embed/audio", "/embed/stream", "/embed/document"):
            content = b"fixture"
            kind = {"/embed/audio":"audio/ogg","/embed/stream":"application/vnd.apple.mpegurl",
                    "/embed/document":"application/pdf"}[path]
        elif path == "/shared":
            time.sleep(.5)
            content, kind = b'<video src="/common.mp4?sig=test"></video>', "text/html"
        elif path in PAGES:
            content, kind = PAGES[path].encode(), "text/html"
        else:
            self.send_error(404)
            return
        self.send_response(status)
        if path == "/download.bin":
            self.send_header("ETag",'"fixture"')
            self.send_header("Accept-Ranges","bytes")
            if status == 206:
                self.send_header("Content-Range",f"bytes {start}-{end}/{len(DATA)}")
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length",str(len(content)))
        self.end_headers()
        self.wfile.write(content)

    def log_message(self, *args):
        pass


def check(cli, root, origin):
    def pack(*args, ok=True):
        r = run([*cli,"packs",*args],capture_output=True,timeout=20)
        assert (r.returncode == 0) == ok, (args, r.stderr[-500:])
        return json.loads(r.stdout) if ok else None

    rev = str(pack()["revision"])
    bad = root/"invalid.json"
    bad.write_text("[]",encoding="utf8")
    pack("install",IDS[0],"--revision",rev,"--file",str(bad),ok=False)
    pack("install",IDS[0],"--revision",rev,"--file",str(ROOT/"Plugins"/IDS[0]/"1.0.0.json"))
    html = root/"offline.html"
    html.write_text('<a href="common.zip"></a><div data-demo-source="original/image"></div>',encoding="utf8")
    test = [*cli,"test-pack",str(bad),str(html),"--url","https://offline.invalid/"]
    bad.write_text('[{"host":"*","attribute":"data-demo-source","kind":"image"}]',encoding="utf8")
    preview=json.loads(run(test,capture_output=True,check=True,timeout=10).stdout)
    assert [a["url"] for a in preview["assets"]]==["https://offline.invalid/original/image"]
    bad.write_text('[{"host":"*","attribute":"data-src], input[value","kind":"file"}]',encoding="utf8")
    assert run(test,capture_output=True,timeout=10).returncode!=0
    proc = Session(cli)
    try:
        proc.call("collection-check",url=origin+"/page/0",local=True,reject=True)
        proc.call("collection-check",url="https://example.org/file?token=fixture",reject=True)
        for name in IDS[1:]:
            proc.call(action="install",plugin=name,revision=int(rev))
        # All callers start before the fixture returns. Refreshes and ordinary
        # reads have different identities. No caller should populate a signed cache.
        requests = [dict(id=i,op="inspect",url=origin+"/shared",local=True,fresh=i>8) for i in range(1,17)]
        proc.proc.stdin.write("".join(json.dumps(r)+"\n" for r in requests))
        proc.proc.stdin.flush()
        answers = [json.loads(proc.proc.stdout.readline()) for _ in requests]
        assert {a["id"] for a in answers} == set(range(1,17))
        assert all(a["value"]["page"]["assets"][0]["url"].endswith("/common.mp4?sig=test") for a in answers)
        assert REQUESTS.count("/shared")==2, REQUESTS.count("/shared")
        proc.call("inspect",url=origin+"/shared",local=True)
        assert REQUESTS.count("/shared")==3
        print("PASS 16 same-page reads, 2 fetches (normal + fresh), no retained signed result")
        failed = []
        matrix = list(cases())
        assert len(matrix) >= 100
        for i,(body,expected) in enumerate(matrix):
            path = "/page/" + str(i)
            PAGES[path] = body
            page = proc.call("inspect",url=origin+path,local=True)["page"]
            got = {(urlsplit(a["url"]).path,a["kind"]) for a in page["assets"]}
            if got != expected or len(got) != len(page["assets"]):
                failed.append((i,body[:100],got,expected))
        assert not failed, (len(failed),failed[:8])
        assert sorted(p for p in REQUESTS if p.startswith("/video-") and p.endswith(".js")) == [
            "/video-0.js", "/video-1.js"], "Exceeded or misplaced the per-tree script budget"
        assert "/video/no-fetch.mp4" not in REQUESTS, "Discovery probed an already declared media file"
        PAGES["/paired"] = '<video src="/main.mp4"></video><iframe src="/embed/1"></iframe><iframe src="/embed/5"></iframe>'
        PAGES["/embed/5"] = '<video data-stream-mp4="/other.mp4"><track src="/other.vtt"></video>'
        paired = proc.call("inspect",url=origin+"/paired",local=True)["page"]["assets"]
        players = {urlsplit(a["url"]).path:a["context"]["player"] for a in paired}
        assert players["/course/lesson/1"] == players["/course/en.vtt"]
        assert players["/other.mp4"] == players["/other.vtt"]
        assert len(set(players.values())) == 3, players
        print("PASS captions tracked their own players across two nested documents")
        print("PASS",len(matrix),"synthetic pages with exact URL paths, kinds and counts")
        proc.call(action="disable",plugin=IDS[0])
        assert not proc.call("inspect",url=origin+"/page/0",local=True)["page"]["assets"]
        proc.call(action="enable",plugin=IDS[0])
        assert proc.call("inspect",url=origin+"/page/0",local=True)["page"]["assets"]
        proc.call("settings",performance="ultra-fast")
        req = dict(asset=dict(url=origin+"/download.bin",kind="file",title="payload.bin",
                              bytes=len(DATA),sha256=DIGEST),action={"kind":"original"},
                   local=True,smart=True,collection="Study",ordinal=3)
        proc.call("download",reject=True,**{**req,"collection":"../unsafe"})
        job = proc.call("download",**req)["queued"]
        for line in proc.proc.stdout:
            message=json.loads(line)
            data=message.get("value",{})
            if message.get("event")=="job" and data.get("id")==job:
                assert data["phase"]=="complete",data
                break
        else:
            raise RuntimeError("Missing completion event")
        file = root/"Downloads"/"Study"/"003 - payload.bin"
        assert sha256(file.read_bytes()).hexdigest()==DIGEST
        assert data["insights"]["range_mode"] and data["insights"]["peak_tasks"] >= 1,data
        assert proc.call("download",**req)=={"skipped":True}
        file.write_bytes(b"local edit")
        proc.call("download",reject=True,**req)
        assert file.read_bytes()==b"local edit"
        print("PASS verified collection delivery, skip, conflict and traversal checks",data["insights"])
    finally:
        proc.close()


if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("binary",type=Path)
    args=p.parse_args()
    with TemporaryDirectory(prefix="ufd-beyond-") as tmp, ThreadingHTTPServer(("127.0.0.1",0),Server) as server:
        root=Path(tmp)/"store"
        cli=[str(args.binary.resolve(strict=True)),"--data-dir",str(root)]
        accept_fixture_policy(cli)
        Thread(target=server.serve_forever,daemon=True).start()
        try:
            check(cli,root,f"http://127.0.0.1:{server.server_port}")
        finally:
            server.shutdown()
