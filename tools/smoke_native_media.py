"""Exercise a portable UFD with an empty component store. FFmpeg only creates and verifies fixtures."""
import argparse
import contextlib
import functools
import http.server
import json
import os
from pathlib import Path
import subprocess
from policy_fixture import policy_version
import tempfile
import threading

def run(*args, env=None, cwd=None):
    p = subprocess.run(list(map(str, args)), capture_output=True, encoding="utf-8", errors="replace", env=env, cwd=cwd, timeout=120)
    if p.returncode:
        raise RuntimeError(f"{Path(args[0]).name} failed: {p.stderr[-3000:]}")
    return p.stdout

class Handler(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *args):
        pass

@contextlib.contextmanager
def server(directory):
    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(Handler, directory=directory)) as httpd:
        thread = threading.Thread(target=httpd.serve_forever, daemon=True)
        thread.start()
        try:
            yield f"http://127.0.0.1:{httpd.server_port}"
        finally:
            httpd.shutdown()
            thread.join()

def main():
    ap=argparse.ArgumentParser()
    for name in ("ufd", "ffmpeg", "ffprobe", "scratch"):
        ap.add_argument("--"+name, required=True, type=Path)
    opt=ap.parse_args()
    opt.scratch.mkdir(parents=True,exist_ok=True)
    env={**os.environ, "PATH":os.path.join(os.environ.get("SystemRoot",""),"System32") if os.name=="nt" else "/nonexistent"}
    with tempfile.TemporaryDirectory(dir=opt.scratch) as tmp:
        root=Path(tmp).resolve()
        store=root/"data"
        def ufd(*args):
            return run(opt.ufd.resolve(),"--quiet","--data-dir",store,*args,env=env)
        ufd("policy", "accept", "--version", policy_version(ufd("policy", "show")))
        caps=json.loads(ufd("media-support"))
        assert not any(caps[k] for k in ("resolver","javascript","processing","portable")), caps
        def generate(*args):
            return run(opt.ffmpeg.resolve(),"-v","error","-y",*args,cwd=root)
        def packets(file, stream):
            fields="packet=pts_time,dts_time,duration_time,data_hash"
            return json.loads(run(opt.ffprobe,"-v","error","-select_streams",stream,"-show_packets",
                "-show_entries",fields,"-show_data_hash","sha256","-of","json",file))["packets"]
        def check_track(source, result, stream):
            expected, actual=packets(source,stream),packets(result,stream)
            assert expected and len(expected)==len(actual),(stream,len(expected),len(actual))
            for a,b in zip(expected,actual):
                assert a["data_hash"]==b["data_hash"],stream
                for key in ("dts_time","pts_time"):
                    assert abs(float(a[key])-float(b[key])) < 0.001,(stream,key,a[key],b[key])
        generate("-f","lavfi","-i","testsrc2=size=160x96:rate=24","-t","2","-c:v","libx264","-bf","2",root/"v.mp4")
        generate("-f","lavfi","-i","sine=frequency=440:sample_rate=48000","-t","2","-c:a","aac",root/"a.m4a")
        (root/"episode.xml").write_text('<rss version="2.0"><channel><title>School</title><item><title>Theme</title><enclosure type="audio/mp4" url="a.m4a"/></item></channel></rss>',encoding="utf-8")
        (root/"episodes.json").write_text(json.dumps({
            "version": "https://jsonfeed.org/version/1.1", "title": "School radio",
            "items": [{"title": "Theme", "attachments": [{"url": "a.m4a", "mime_type": "audio/mp4"}]}]
        }), encoding="utf-8")
        (root/"index.html").write_text('<title>Presentation</title><audio src="intro.m4a"></audio><iframe src="about:blank" data-src="/player.html" allowfullscreen></iframe><link rel="alternate" type="application/feed+json" href="episodes.json">',encoding="utf-8")
        (root/"player.html").write_text('<script type="application/json">{"player":{"sources":[{"file":"v.mp4","type":"video/mp4"}]}}</script>',encoding="utf-8")
        (root/"robots.txt").write_text("User-agent: *\nDisallow: /blocked-player.html\n", encoding="utf-8")
        (root/"crawl.html").write_text('<a href="/blocked-player.html">blocked</a><iframe data-src="player.html" allowfullscreen></iframe><link rel="alternate" type="application/feed+json" href="episodes.json">', encoding="utf-8")
        with server(root) as base:
            def get(source,output,*args):
                return ufd("get",source,"--output",root/output,"--allow-private",*args)
            page=json.loads(ufd("resolve",base+"/index.html","--allow-private"))
            assert {(a["kind"],a["url"].rsplit("/",1)[-1]) for a in page["assets"] if a["kind"] in {"video","audio"}}=={("audio","intro.m4a"),("video","v.mp4"),("audio","a.m4a")},page
            feed=json.loads(ufd("resolve",base+"/episode.xml","--allow-private"))
            assert feed["assets"][0]["title"]=="Theme.m4a",feed
            json_feed=json.loads(ufd("resolve",base+"/episodes.json","--allow-private"))
            assert json_feed["title"]=="School radio" and json_feed["assets"][0]["title"]=="Theme.m4a",json_feed
            site=json.loads(ufd("crawl",base+"/crawl.html","--allow-private","--depth","1","--pages","4"))
            assert {a["url"] for a in site["assets"]}=={base+"/v.mp4",base+"/a.m4a"},site
            assert {p["url"] for p in site["pages"]}=={base+"/crawl.html",base+"/player.html",base+"/episodes.json"},site
            for layout in ("flat","fragmented"):
                video="v.mp4"
                audio="a.m4a"
                if layout=="fragmented":
                    for original,dst in [(video,"vf.mp4"),(audio,"af.m4a")]:
                        generate("-i",root/original,"-c","copy","-movflags","+frag_keyframe+empty_moov+default_base_moof",root/dst)
                    video,audio="vf.mp4","af.m4a"
                output=layout+".mp4"
                get(base+"/"+video,output,"--merge-audio",base+"/"+audio)
                check_track(root/video,root/output,"v")
                check_track(root/audio,root/output,"a")
            # An extensionless HLS manifest still produces an MP4, including both tracks.
            generate("-i",root/"flat.mp4","-c","copy","-hls_segment_type","fmp4","-hls_time","1",
                "-hls_playlist_type","vod","-hls_segment_filename",root/"segment-%d.m4s",root/"stream.m3u8")
            (root/"stream").write_bytes((root/"stream.m3u8").read_bytes())
            get(base+"/stream","stream-output.mp4","--manifest")
            # Compare with the actual MP4 fragments. A playlist demuxer may add Annex B framing.
            playlist=(root/"stream.m3u8").read_text(encoding="utf-8")
            segments=[root/line for line in playlist.splitlines() if line and not line.startswith("#")]
            joined=root/"fragment-input.mp4"
            joined.write_bytes((root/"init.mp4").read_bytes()+b"".join(p.read_bytes() for p in segments))
            assert joined.read_bytes()==(root/"stream-output.mp4").read_bytes()
            for stream in ("v","a"):
                check_track(joined,root/"stream-output.mp4",stream)
            get(base+"/flat.mp4","theme.m4a","--original-audio")
            check_track(root/"flat.mp4",root/"theme.m4a","a")
            assert not packets(root/"theme.m4a","v")
        assert not list((store/"components").iterdir())
        print("PASS empty portable store, lazy player, RSS and JSON Feed enclosures, flat and fragmented MP4 merge, extensionless fMP4 HLS, original M4A; packet hashes and PTS/DTS matched.")

if __name__=="__main__":
    main()
