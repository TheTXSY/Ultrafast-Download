"""Exercise only disposable stores. Optional signed update test needs the maintainer's Windows key."""
import argparse
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import threading
from fixture_policy import accept_fixture_policy


class Fixture(BaseHTTPRequestHandler):
    def do_GET(self):
        data = (b'<title>Gallery</title><section data-pswp-src="/folio/original"></section>'
                b'<button data-mp3="/programme/sound"></button>'
                b'<button data-pdf-url="/class/notes"></button>'
                b'<a data-pdf-url="/login/return?code=secret&state=fixture"></a>')
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, *args):
        pass


class Session:
    def __init__(self, cli):
        self.proc = subprocess.Popen([*cli, "desktop-session"], stdin=subprocess.PIPE,
                                     stdout=subprocess.PIPE, encoding="utf8")

    def call(self, op="web-plugins", reject=False, **args):
        p = self.proc
        p.stdin.write(json.dumps(dict(id=1,op=op,**args))+"\n")
        p.stdin.flush()
        for line in p.stdout:
            r = json.loads(line)
            if r.get("id") != 1:
                continue
            if reject:
                assert r.get("error"), r
                return
            assert "error" not in r, r
            return r["value"]
        raise RuntimeError("core closed")

    def close(self):
        self.proc.stdin.close()
        self.proc.wait(timeout=15)


def check_packs(cli, root):
    proc = Session(cli)
    call = proc.call
    server = ThreadingHTTPServer(("127.0.0.1",0),Fixture)
    threading.Thread(target=server.serve_forever,daemon=True).start()
    try:
        revision = call()["revision"]
        install = lambda name: call(action="install", plugin=name, revision=revision)
        for name in ("players","documents","gallery","lang-de","lang-es","lang-ja","lang-zh-tw"):
            install(name)
        active=call(action="rules")
        assert len(active["languages"])==4 and not active["filters"]
        def inspect():
            page = call("inspect",url=f"http://127.0.0.1:{server.server_port}/",local=True)["page"]
            return {a["url"].split("/")[-1]:a["kind"] for a in page["assets"]}
        found=inspect()
        assert found.get("original")=="image" and found.get("sound")=="audio" and found.get("notes")=="file", found
        assert "secret" not in str(found)
        call(action="disable",plugin="gallery")
        assert "original" not in inspect()
        call(action="enable",plugin="gallery")
        assert "original" in inspect()
        call("settings",patch_language="de")
        proc.close()
        proc = Session(cli)
        call = proc.call
        settings = call("init")["settings"]
        assert settings["patch_language"]=="de" and settings["interface_language"]=="en"
        path=root/"web-plugins"/"pack-lang-de.json"
        record=json.loads(path.read_bytes())
        record["current"]["payload"]+=" "
        path.write_text(json.dumps(record),"utf-8")
        assert len(call(action="rules")["languages"])==3
        call("settings",patch_language="de",reject=True)
        call(action="remove",plugin="lang-de")
        assert not path.exists()
        print("PASS site selectors, OAuth exclusion, enable/disable, four locales, restart, tamper rejection")
    finally:
        proc.close()
        server.shutdown()
        server.server_close()


def check_update(package, tmp):
    # Rebuild an actual clean package from a previous portable copy with older documentation.
    prior=tmp/"before"
    shutil.copytree(package,prior)
    readme=prior/"README.md"
    old=hashlib.sha256(readme.read_bytes()).hexdigest()
    readme.write_bytes(b"Prior test build\n")
    sums=prior/"SHA256SUMS"
    sums.write_bytes(sums.read_bytes().replace(old.encode(),hashlib.sha256(readme.read_bytes()).hexdigest().encode()))
    # An inert stand-in for the old desktop executable. Only the real CLI is run.
    gui=prior/"UFD.exe"
    previous_gui=hashlib.sha256(gui.read_bytes()).hexdigest()
    gui.write_bytes(b"Old desktop placeholder")
    sums.write_bytes(sums.read_bytes().replace(previous_gui.encode(),hashlib.sha256(gui.read_bytes()).hexdigest().encode()))
    result=tmp/"patch"
    subprocess.run([sys.executable,"-B","tools/make_program_patch.py",prior,package,result,
                    "--platform","windows-x86_64","--revision","1"],check=True)
    file,=result.glob("*/windows-x86_64.json")
    obj,other,desktop=sorted((file.parent/"objects").iterdir(),key=lambda p:p.stat().st_size)
    data=tmp/"data"
    cli=[str(prior/"ufd-cli.exe"),"--data-dir",str(data)]
    accept_fixture_policy(cli)
    proc=Session(cli)
    try:
        def query(action="check",digest=None,reject=False):
            return proc.call("program-update",file=str(file),action=action,digest=digest,reject=reject)
        plan=query()
        assert sorted(plan["changes"])==["README.md","SHA256SUMS","UFD.exe"],plan
        assert plan["bytes"]==obj.stat().st_size+other.stat().st_size+desktop.stat().st_size
        query("prepare","not-approved",True)
        raw=file.read_bytes()
        file.write_bytes(raw.replace(b"README.md",b"READMe.md"))
        query(reject=True)
        file.write_bytes(raw)
        good=obj.read_bytes()
        obj.write_bytes(bytes([good[0]^1])+good[1:])
        query("prepare",plan["digest"],True)
        assert not list((data/"updates").iterdir())
        obj.write_bytes(good)
        saved=other.read_bytes()
        other.unlink()
        query("prepare",plan["digest"],True)
        assert not list((data/"updates").iterdir())
        other.write_bytes(saved)
        ready=query("prepare",plan["digest"])
        dest=Path(ready["folder"])
        assert dest.parent.samefile(data/"updates"), (dest.parent, data/"updates")
        assert readme.read_bytes()==b"Prior test build\n"
        assert gui.read_bytes()==b"Old desktop placeholder"
        content=lambda d:{p.relative_to(d):hashlib.sha256(p.read_bytes()).digest() for p in d.rglob("*") if p.is_file()}
        assert content(dest)==content(package)
        assert query()["folder"]==str(dest)
        unexpected = dest/"unexpected.test"
        unexpected.write_text("harmless fixture")
        query(reject=True)
        unexpected.unlink()
        (dest/"README.md").write_bytes(b"Unexpected edit")
        query(reject=True)
        print("PASS signed differential, modified manifest, stale confirmation, broken/missing component, retry, byte-exact reconstruction and recheck")
    finally:
        proc.close()


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cli",type=Path)
    parser.add_argument("--signed-portable",type=Path,help="Clean Windows package for local maintainer test")
    args=parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="ufd-patches-") as tmp:
        root=Path(tmp)/"profile"
        cli=[str(args.cli.resolve()),"--data-dir",str(root)]
        accept_fixture_policy(cli)
        check_packs(cli,root)
        if args.signed_portable:
            check_update(args.signed_portable.resolve(), Path(tmp))
