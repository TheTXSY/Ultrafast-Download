"""Local range server and real desktop pipe. Requires FFmpeg on PATH."""
import hashlib
import json
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import time
from fixture_policy import accept_fixture_policy
from smoke_patches import Session


def check(root, cli):
    film = root / "flow.mp4"
    subprocess.run(["ffmpeg","-nostdin","-v","error","-f","lavfi","-i",
        "testsrc2=size=320x180:rate=24:duration=12","-f","lavfi","-i",
        "sine=frequency=440:duration=12","-c:v","libx264","-threads","2",
        "-preset","ultrafast","-g","48","-c:a","aac", str(root/"base.mp4")], check=True,timeout=45)
    subprocess.run(["ffmpeg","-nostdin","-v","error","-stream_loop","55",
        "-i",str(root/"base.mp4"),"-c","copy",str(film)],check=True,timeout=45)
    total = film.stat().st_size
    spans = []
    fast = threading.Event()

    class Source(BaseHTTPRequestHandler):
        def log_message(self,*args):
            pass

        def do_GET(self):
            a,b = self.headers["Range"].split("=")[1].split("-")
            a,b = int(a),min(int(b or total-1),total-1)
            self.send_response(206)
            self.send_header("Content-Type","video/mp4")
            self.send_header("Content-Range",f"bytes {a}-{b}/{total}")
            self.send_header("Content-Length",str(b-a+1))
            self.send_header("ETag",'"flow-1"')
            self.end_headers()
            if b>a:
                spans.append((a,b))
            with film.open("rb") as stream:
                stream.seek(a)
                while a<=b:
                    chunk=stream.read(min(65536,b-a+1))
                    try:
                        self.wfile.write(chunk)
                    except (ConnectionError, BrokenPipeError):
                        return  # An in-flight response can end early on pause.
                    fast.wait(0.018)
                    a+=len(chunk)

    with ThreadingHTTPServer(("127.0.0.1",0),Source) as server:
        threading.Thread(target=server.serve_forever,daemon=True).start()
        session=Session(cli)
        try:
            session.call("settings",performance="lite")
            asset=dict(kind="video",url=f"http://127.0.0.1:{server.server_port}/flow.mp4",title="flow.mp4")
            job=session.call("download",asset=asset,local=True,action=dict(kind="original"))["queued"]
            for line in session.proc.stdout:
                event=json.loads(line)
                progress=event.get("value",{})
                if event.get("event")=="job":
                    raise AssertionError(progress)
                if (progress.get("insights") or {}).get("live_preview"):
                    break
            assert session.call("live-source",task=job)["url"]==asset["url"]
            session.call("focus-open",visit=1,liveTask="invalid",asset=asset,start=0,reject=True)
            start=time.monotonic()
            info=session.call("focus-open",visit=2,asset=asset,start=460,liveTask=job)
            assert info["video"] and info["audio"] and info["from"]<=460<info["to"],info
            frame=session.call("focus-frame",visit=2,start=461)
            assert frame.startswith("iVBOR")
            frames=session.call("focus-play",visit=2,start=461,end=462)
            print("Preview",info,"frames",len(frames),flush=True)
            assert len(frames)==12
            assert len(session.call("focus-wave",visit=2,start=461,end=462))==256
            before=sum(b-a+1 for a,b in spans)
            assert before < total and not (root/"data"/"Downloads"/film.name).exists(), (before,total)
            print(f"PASS live seek, frame, video and waveform at {time.monotonic()-start:.2f}s, {before}/{total} bytes requested",flush=True)
            session.call("focus-close",visit=2)
            fast.set()
            for line in session.proc.stdout:
                packet=json.loads(line)
                if packet.get("event")=="job":
                    result=packet["value"]
                    assert result["phase"]=="complete",result
                    assert hashlib.sha256(Path(result["path"]).read_bytes()).digest()==hashlib.sha256(film.read_bytes()).digest()
                    break
            else:
                raise AssertionError("no completion")
            cursor=0
            for a,b in sorted(spans):
                assert a==cursor,(a,cursor)
                cursor=b+1
            assert cursor==total
            print("PASS disjoint coverage, SHA-256 and delivery",len(spans),"ranges", flush=True)

            # The recovered desktop job has no in-memory request. Its live
            # preview must still identify the original source after resume.
            fast.clear()
            asset = dict(asset, title="resume.mp4", url=asset["url"].replace("flow.mp4", "resume.mp4"))
            def await_live():
                for line in session.proc.stdout:
                    event=json.loads(line)
                    value=event.get("value",{})
                    if event.get("event") in ("failed","job"):
                        raise AssertionError(value)
                    if (value.get("insights") or {}).get("live_preview"):
                        return
                raise AssertionError("missing live preview event")
            other = session.call("download",asset=asset,local=True,action=dict(kind="original"))["queued"]
            await_live()
            session.call("pause",task=other)
            session.close()
            session=Session(cli)
            session.call("live-source",task=other,reject=True)
            assert session.call("resume",task=other,local=True)["queued"] == other
            await_live()
            assert session.call("live-source",task=other)["url"] == asset["url"]
            session.call("pause",task=other)
            print("PASS preview source after pause, process restart and resume",flush=True)
        finally:
            fast.set()
            session.close()
            server.shutdown()


def archive(root, cli):
    import zipfile
    from smoke_focus import site
    path = root / "notes.zip"
    data = b"Presentation notes and annotations. " * 20
    with zipfile.ZipFile(path, "w") as z:
        z.writestr("padding.bin", bytes(4 * 1024 * 1024))
        z.writestr("chapter/notes.txt", data, compress_type=zipfile.ZIP_DEFLATED)
        z.writestr("../escape.txt", b"must not be listed")
        z.writestr("bomb.txt", bytes(100000), compress_type=zipfile.ZIP_DEFLATED)
    with site(root) as (base, requests):
        s = Session(cli)
        try:
            asset = dict(kind="file", title="notes.zip", url=base+"notes.zip")
            entries = s.call("zip-list", asset=asset, local=True)
            assert [entry["name"] for entry in entries] == ["padding.bin","chapter/notes.txt"], entries
            s.call("zip-list", asset={**asset,"sha256":"a"*64},local=True,reject=True)
            s.call("zip-list", asset={**asset,"url":base+"notes.zip?weak"},local=True,reject=True)
            req = dict(asset={**asset,"title":"notes.txt"}, action=dict(kind="original"),local=True)
            def finish(task):
                for line in s.proc.stdout:
                    packet=json.loads(line)
                    if packet.get("event")=="failed" and packet["value"]["id"]==task:
                        return {"phase":"failed",**packet["value"]}
                    if packet.get("event")=="job" and packet["value"]["id"]==task:
                        return packet["value"]
                raise AssertionError("missing job")
            record = finish(s.call("download", **req, zipMember=entries[1]["key"])["queued"])
            assert record["phase"]=="complete" and Path(record["path"]).read_bytes()==data,record
            amount = sum(n for _,n in requests)
            assert amount < path.stat().st_size // 8
            print(f"PASS remote directory, extraction, digest and size guards ({amount}/{path.stat().st_size} bytes)",flush=True)
            with zipfile.ZipFile(path, "a") as z:
                z.writestr("added.txt", b"new")
            stale = finish(s.call("download",**req,basename="stale",zipMember=entries[1]["key"])["queued"])
            assert stale["phase"]=="failed" and "压缩包已变化" in stale["detail"],stale
            assert not (root/"data"/"Downloads"/"stale.txt").exists()
            print("PASS changed ZIP blocked without publishing")
        finally:
            s.close()


if __name__=="__main__":
    with tempfile.TemporaryDirectory(prefix="ufd-flow-") as temp:
        cli=[str(Path(sys.argv[1]).resolve()),"--data-dir",str(Path(temp)/"data")]
        accept_fixture_policy(cli)
        archive(Path(temp),cli)
        check(Path(temp),cli)
