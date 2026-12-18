"""Disposable non-media In Focus fixtures for the real desktop session and offscreen UI."""
import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile
import threading
import zipfile
import zlib

from fixture_policy import accept_fixture_policy
from smoke_focus import site


def raster(width, height):
    def chunk(kind, payload):
        return (struct.pack(">I", len(payload)) + kind + payload +
                struct.pack(">I", zlib.crc32(kind + payload)))
    # A smooth gradient and a one-pixel grid make downsampled exports detectable.
    body = b''.join(b'\0' + bytes(v for x in range(width) for v in (
        25 + 155 * x // width, 93 + 136 * y // height, 130 + (x + y) % 65))
        for y in range(height))
    return (b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
            + chunk(b'IDAT', zlib.compress(body)) + chunk(b'IEND', b''))


def pdf():
    result = b"%PDF-1.5\n"
    offsets = []
    for entry in [b"/Type /Catalog /Pages 2 0 R",
                  b"/Type /Pages /Kids [3 0 R 4 0 R] /Count 2",
                  b"/Type /Page /Parent 2 0 R /Resources << >> /MediaBox [0 0 400 200] /Contents 5 0 R",
                  b"/Type /Page /Parent 2 0 R /Resources << >> /MediaBox [0 0 200 400] /Contents 6 0 R"]:
        offsets.append(len(result))
        result += b"%d 0 obj\n<< %s >>\nendobj\n" % (len(offsets), entry)
    for draw in (b"0.2 0.6 0.8 rg 0 0 400 200 re f", b"0.2 0.7 0.6 rg 10 10 180 380 re f"):
        offsets.append(len(result))
        result += b"%d 0 obj\n<< /Length %d >>\nstream\n%s\nendstream\nendobj\n" % (len(offsets), len(draw), draw)
    start = len(result)
    result += b"xref\n0 7\n0000000000 65535 f \n"
    for offset in offsets:
        result += b"%010d 00000 n \n" % offset
    return result + b"trailer\n<< /Size 7 /Root 1 0 R >>\nstartxref\n%d\n%%%%EOF\n" % start


def woff(sfnt):
    """Wrap a local font's own table data in a WOFF1 container for testing."""
    flavor, count = struct.unpack_from(">4sH",sfnt)
    entries = bytearray()
    data = bytearray()
    offset = 44 + 20*count
    original = 12 + 16*count
    for n in range(count):
        tag, crc, start, length = struct.unpack_from(">4sIII",sfnt,12 + n*16)
        raw = sfnt[start:start+length]
        part = min((raw,zlib.compress(raw)),key=len)
        entries += struct.pack(">4sIIII",tag,offset+len(data),len(part),length,crc)
        data += part + b"\x00" * (-len(part)%4)
        original += length + (-length%4)
    return (struct.pack(">4s4sIHHIHHIIIII",b"wOFF",flavor,offset+len(data),count,0,original,
                        1,0,0,0,0,0,0) + entries + data)


def fixtures(root, woff2=None, ffmpeg=None):
    image = raster(1680, 840)
    (root / "gradient.png").write_bytes(image)
    (root / "badge.svg").write_text('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 16">'
        '<circle fill="#28766a" cx="16" cy="8" r="7"/></svg>',encoding="utf-8")
    notes = "演讲准备 🎨\r\n第一章 · 海面上的光\r\n\r\nLa lumière sur la mer.\nThe light on the water.\n"
    (root / "notes.md").write_bytes(notes.encode())
    (root / "ideas.txt").write_bytes(notes.encode("utf-16"))
    (root / "table.csv").write_bytes("名称,价格\n纸张,30".encode("gb18030"))
    (root / "long.txt").write_text("x\n"*550+"tail", encoding="utf-8")
    (root / "wide.png").write_bytes(raster(16_385, 1))
    (root / "handout.pdf").write_bytes(pdf())
    (root / "bad.pdf").write_bytes(b"%PDF-1.5\nbroken")
    (root / "bad.txt").write_bytes(b"\0binary\0")
    (root / "fake.png").write_bytes(b"MZ" + b"\0"*190)
    (root / "read.bin").write_bytes(b"not an import type")
    font = (Path(os.environ.get("WINDIR","C:/Windows"))/"Fonts/arial.ttf" if os.name=="nt"
            else Path("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"))
    if font.is_file():
        shutil.copyfile(font,root/"type.ttf")
        if os.name == "nt":
            (root/"type.woff").write_bytes(woff(font.read_bytes()))
    if woff2 and os.name == "nt":
        shutil.copyfile(woff2,root/"web.woff2")
    if ffmpeg:
        for ext, codec in [("jpg","mjpeg"),("webp","libwebp"),("gif","gif"),("tiff","tiff"),("bmp","bmp"),
                           ("avif","libaom-av1")]:
            if ext=="avif" and os.name!="nt":
                continue
            dest = root/("sample."+ext)
            subprocess.run([ffmpeg,"-hide_banner","-loglevel","error","-nostdin","-i",root/"gradient.png",
                            "-vf","scale=192:108","-frames:v","1","-c:v",codec,"-threads","2",dest], check=True,timeout=30)
            if ext=="jpg":
                raw=dest.read_bytes()
                exif=b"Exif\0\0II*\0\x08\0\0\0\x01\0"+struct.pack("<HHIII",274,3,1,6,0)
                dest.write_bytes(raw[:2]+b"\xff\xe1"+struct.pack(">H",len(exif)+2)+exif+raw[2:])

    def make(name, entries):
        with zipfile.ZipFile(root / name, 'w', zipfile.ZIP_DEFLATED) as z:
            for entry, data in entries.items():
                z.writestr(entry, data)
    types = {"[Content_Types].xml": "<Types/>"}
    make("talk.pptx", {**types,
        "ppt/presentation.xml": '<root xmlns:r="urn:rels"><sldId r:id="two"/><sldId r:id="one"/></root>',
        "ppt/_rels/presentation.xml.rels": '<root><Relationship Id="one" Target="slides/slide1.xml"/>'
             '<Relationship Id="two" Target="slides/slide2.xml"/></root>',
        "ppt/slides/slide1.xml": "<slide><p><t>Conclusion</t></p></slide>",
        "ppt/slides/slide2.xml": "<slide><p><t>First slide</t></p><p><t>你好</t></p></slide>",
        "ppt/media/image1.png": image})
    make("handout.docx", {**types, "word/document.xml":
        '<w:document xmlns:w="urn:doc"><w:body><w:p><w:r><w:t>听众</w:t></w:r></w:p><w:p><w:t>Audience</w:t></w:p></w:body></w:document>',
        "word/media/sea.png": image})
    make("notes.docx", {**types, "word/document.xml": '<body>' +
         ''.join(f'<p>Line {i}</p>' for i in range(512)) + '<p>Final 🎨 page</p></body>'})
    make("table.xlsx", {**types, "xl/sharedStrings.xml": '<sst><si><t>Good</t></si></sst>',
        "xl/worksheets/sheet1.xml": '<worksheet><sheetData><row><c t="s" r="A1"><v>0</v></c>'
        '<c r="C1"><f>formula</f><v>39</v></c></row></sheetData></worksheet>'})
    make("reader.epub", {"META-INF/container.xml":'<container><rootfile full-path="s/book.opf"/></container>',
        "s/book.opf":'<package><item id="b" href="b.xhtml"/><itemref idref="b"/></package>',
        "s/a.xhtml":"<html><body>Second</body></html>",
        "s/b.xhtml":"<html><head>Hidden</head><body><p>First</p><script>hidden</script></body></html>"})
    make("letter.odt", {"META-INF/manifest.xml":"<manifest/>",
        "content.xml":"<doc><body><p>Letter</p><p>Two</p></body></doc>"})
    make("bundle.zip", {"art/海.png":image, "words/text.txt":notes, "extra/skip.dat":b"ignored"})
    for ext,manifest in [("ora","stack.xml"),("kra","maindoc.xml")]:
        make("art."+ext, {manifest:"<image/>","data/layer.png":image,"mergedimage.png":raster(84,42)})
    make("art.sketch", {"meta.json":"{}","document.json":"{}","images/51e":image,
                        "previews/preview.png":raster(84,42)})
    make("map.kmz", {"doc.kml":"<kml><name>海</name></kml>", "images/map.png":image})
    make("unsafe.zip", {"../wrong.txt":b"inert"})
    make("dtd.docx", {**types, "word/document.xml":'<!DOCTYPE doc [<!ENTITY hello "text">]><doc>&hello;</doc>'})
    (root / "index.html").write_text("<title>演讲素材 · 演示文稿</title>" +
        "".join(f'<a download href="{name}">{name}</a>' for name in
                ["gradient.png", "notes.md", "handout.pdf", "talk.pptx", "bundle.zip", "table.xlsx",
                 "handout.docx", "reader.epub", "letter.odt", "table.csv", "badge.svg", "type.ttf", "notes.docx"]
                if (root/name).is_file()), encoding="utf-8")


def session(cli, root, base, requests, cycles=0):
    proc = subprocess.Popen([*cli, "desktop-session"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                            text=True, encoding="utf-8")
    seq = visit = 0
    saved = {}
    watchdog = threading.Timer(125+cycles*10, proc.kill)
    watchdog.start()

    def read():
        line = proc.stdout.readline()
        assert line, ("desktop session exited",proc.poll())
        return json.loads(line)

    def call(op, reject=False, **values):
        nonlocal seq
        seq += 1
        proc.stdin.write(json.dumps(dict(op=op,id=seq,local=True,**values)) + "\n")
        proc.stdin.flush()
        while True:
            msg = read()
            if msg.get("id") == seq:
                assert ("error" in msg) == reject, (op, msg.get("error"), list(values))
                return msg.get("value")

    def open_asset(name, local=False, reject=False):
        nonlocal visit
        visit += 1
        asset = dict(kind="image" if name.endswith(".png") else "file",
                     url=(root/name).as_uri() if local else base+name, title=name)
        index = call("focus-document",visit=visit,asset=asset,reject=reject)
        if not reject:
            assert index["sha256"] == hashlib.sha256((root/name).read_bytes()).hexdigest()
            asset["sha256"] = index["sha256"]
            return asset, index["parts"]

    def page(i=0, reject=False, text_page=0, revision=0):
        return call("focus-page",visit=visit,part=i,reject=reject,textPage=text_page,revision=revision)

    def page_burst():
        nonlocal seq
        pending = set()
        for rev in range(1,33):
            seq += 1
            pending.add(seq)
            proc.stdin.write(json.dumps(dict(op="focus-page",id=seq,visit=visit,part=(1 if rev==32 else 2),
                                             revision=rev))+"\n")
        proc.stdin.flush()
        while pending:
            message = read()
            if message.get("id") in pending:
                pending.remove(message["id"])
                if message["id"] == seq:
                    assert message.get("value",{}).get("text") == "Conclusion", message.get("error")
        page(2,True,revision=31)

    def save(asset, part, selection, basename, fail=False):
        job = call("download",asset=asset,action=dict(kind="excerpt",part=part,selection=selection),
                   basename=basename)["queued"]
        while True:
            event = read()
            content = event.get("value", {})
            if content.get("id") == job and (event.get("event") == "failed" or
                (event.get("event") == "job" and content.get("phase") in ("complete","failed","quarantined","awaiting-scan"))):
                assert (content.get("phase") != "complete") == fail, content
                break
        path = root / "data" / "Downloads" / (basename + (".png" if selection["as"] == "picture" else ".txt"))
        assert path.exists() != fail, path
        if not fail:
            saved[path] = job
        return path

    try:
        asset, _ = open_asset("gradient.png")
        frame = page()
        assert (frame["width"],frame["height"]) == (1680,840)
        assert struct.unpack(">II",base64.b64decode(frame["image"])[16:24]) == (1440,720)
        before = list(requests)
        crop = {"as":"picture","x":255,"y":85,"width":490,"height":317}
        out = save(asset,0,crop,"picture")
        assert struct.unpack(">II",out.read_bytes()[16:24]) == (490,317)
        assert requests == before, "Repeated the preview transfer"
        save(asset,0,dict(crop,x=1600),"invalid",True)
        visit += 1
        delivered = dict(kind="image",url=out.as_uri(),title=out.name)
        call("focus-document",visit=visit,asset=delivered,task=saved[out])
        assert page()["width"] == 490
        call("focus-close",visit=visit)
        raw = out.read_bytes()
        out.write_bytes(raster(490,317))
        try:
            visit += 1
            call("focus-document",visit=visit,asset=delivered,task=saved[out],reject=True)
        finally:
            out.write_bytes(raw)
        visit += 1
        other = dict(delivered,url=(root/"gradient.png").as_uri())
        call("focus-document",visit=visit,asset=other,task=saved[out],reject=True)
        print("PASS queue rejects a different file and a changed image with identical dimensions")
        open_asset("wide.png",True)
        page(reject=True)
        print("PASS full-resolution crop, snapshot reuse, invalid rectangle rejection")
        vector, _ = open_asset("badge.svg",True)
        icon = page()
        assert (icon["width"],icon["height"]) == (2048,1024)
        save(vector,0,dict(crop,x=780,y=340),"vector")
        (root/"linked.svg").write_text('<svg xmlns="http://www.w3.org/2000/svg"><image href="'+base+
            'gradient.png"/></svg>',encoding="utf-8")
        before = list(requests)
        open_asset("linked.svg",True)
        assert "gradient.png" in page()["text"] and before == requests
        print("PASS SVG raster export and inert external reference with no extra request")
        if (root/"type.ttf").exists():
            face,_ = open_asset("type.ttf",True)
            sample = page()
            assert (sample["width"],sample["height"]) == (1800,900)
            save(face,0,crop,"glyph")
            print("PASS installed font file read only as data, sample export")
        for font in ("type.woff", "web.woff2"):
            if (root/font).is_file():
                src,_ = open_asset(font,True)
                assert page()["width"] == 1800
                save(src,0,crop,"sample-"+font.split(".")[1])
                print("PASS webfont",font)
        for ext in ("jpg","webp","gif","tiff","bmp","avif"):
            if (root/("sample."+ext)).is_file():
                src, _ = open_asset("sample."+ext,True)
                view = page()
                assert (view["width"],view["height"]) == ((108,192) if ext=="jpg" else (192,108))
                save(src,0,dict(crop,x=12,y=18,width=65,height=70),"cut-"+ext)
                print("PASS crop",ext)
        for local in (False,True):
            asset, _ = open_asset("ideas.txt" if local else "notes.md",local)
            assert page()["text"].startswith("演讲准备 🎨\n")
            selected = {"as":"text","start":5,"end":7}
            assert save(asset,0,selected,"unicode"+str(local)).read_bytes() == "🎨".encode()
            save(asset,0,dict(selected,end=6),"split"+str(local),True)
            call("focus-close",visit=visit)
            page(reject=True)
        for name, text in [("table.csv","名称,价格\n纸张,30"),("handout.docx","听众\nAudience"),
            ("table.xlsx","Good\t\t39"),("reader.epub","First"),("letter.odt","Letter\nTwo")]:
            open_asset(name,True)
            actual = page()["text"]
            assert actual == text,(name,actual)
        open_asset("long.txt",True)
        assert page(1,revision=8)["text"].endswith("tail")
        page(0,True,revision=7)
        doc, _ = open_asset("notes.docx",True)
        assert page()["pages"] == 2 and page(text_page=1)["text"] == "Final 🎨 page"
        page(text_page=2,reject=True)
        selection = {"as":"text","page":1,"start":6,"end":8}
        assert save(doc,0,selection,"end-of-document").read_text(encoding="utf-8") == "🎨"
        save(doc,0,dict(selection,page=3),"missing-page",True)
        print("PASS out-of-order page requests, oversized PNG rejection, last-page DOCX excerpt and invalid page")
        print("PASS Unicode, surrogate boundaries, GB18030, pagination, DOCX, XLSX, EPUB and ODT")
        for name in ("bundle.zip","talk.pptx"):
            asset, parts = open_asset(name)
            i = len(parts) - 1 if name.endswith(".pptx") else 0
            assert len(parts) == (3 if i else 2) and page(i)["width"] == 1680,parts
            if i:
                assert page()["text"] == "First slide\n你好" and page(1)["text"] == "Conclusion"
            else:
                assert "海" in parts[0] and page(1)["text"].startswith("演讲")
            save(asset,i,crop,name.split('.')[0])
        print("PASS real ZIP member extraction, slide order and embedded picture export")
        page_burst()
        print("PASS 32 overlapping page requests, latest slide wins")
        for name in ("art.ora","art.kra","art.sketch"):
            asset, parts = open_asset(name,True)
            assert len(parts)==2 and page()["width"] == 84 and page(1)["width"] == 1680,parts
        open_asset("map.kmz",True)
        assert "海" in page()["text"] and page(1)["width"] == 1680
        print("PASS layered design composites, embedded images and KMZ")
        if os.name == "nt":
            doc, names = open_asset("handout.pdf")
            assert len(names) == 2
            a,b = page(),page(1)
            assert a["width"] == 2 * a["height"] and b["height"] == 2*b["width"]
            save(doc,1,crop,"pdf-crop")
            open_asset("bad.pdf",True,True)
            print("PASS two Windows PDF page orientations, extracted PNG and damaged PDF rejection")
        for name in ("unsafe.zip","fake.png","bad.txt","read.bin"):
            open_asset(name,True,True)
        open_asset("dtd.docx",True)
        page(reject=True)
        page(9999,True)
        call("focus-page",visit=visit-1,part=0,reject=True)
        stale, _ = open_asset("table.csv")
        call("focus-close",visit=visit)
        original = (root/"table.csv").read_bytes()
        (root/"table.csv").write_bytes(b"changed")
        try:
            save(stale,0,{"as":"text","start":0,"end":2},"changed",True)
        finally:
            (root/"table.csv").write_bytes(original)
        print("PASS unsafe archive, invalid content, disabled DTD, stale visit and changed source rejection")
        if cycles:
            store = root/"data"/"staging"
            initial = set(store.iterdir())
            for n in range(1,cycles+1):
                for name, part, key in [("gradient.png",0,"image"),("talk.pptx",2,"image"),
                                        ("badge.svg",0,"image"),("notes.docx",0,"text")]:
                    open_asset(name)
                    assert key in page(part)
                    call("focus-close",visit=visit)
                assert set(store.iterdir()) == initial, "Leaked staging material"
                print("CYCLE",proc.pid,n,flush=True)
    finally:
        proc.stdin.close()
        proc.wait(timeout=8)
        watchdog.cancel()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("ufd", type=Path)
    parser.add_argument("--dotnet")
    parser.add_argument("--woff2",type=Path,help="Optional local WOFF2 test font for Windows")
    parser.add_argument("--cycles",type=int,default=0,help="Repeat open, render and close of four sources")
    parser.add_argument("--ffmpeg",type=Path,help="Optional test image encoder with AV1 support")
    parser.add_argument("--scratch", type=Path)
    parser.add_argument("--ui-only",action="store_true")
    parser.add_argument("--language",default="zh-CN",choices=["en","fr","zh-CN"])
    args = parser.parse_args()
    if args.ffmpeg:
        args.ffmpeg = args.ffmpeg.resolve(strict=True)
        os.environ["PATH"] = str(args.ffmpeg.parent) + os.pathsep + os.environ["PATH"]
    with tempfile.TemporaryDirectory(prefix="ufd-excerpts-",dir=args.scratch) as directory:
        root = Path(directory).resolve()
        cli = [str(args.ufd.resolve(strict=True)),"--data-dir",str(root/"data")]
        accept_fixture_policy(cli)
        fixtures(root,args.woff2,args.ffmpeg)
        with site(root) as (base, requests):
            if not args.ui_only:
                session(cli,root,base,requests,args.cycles)
                if args.dotnet:
                    cli[2] = str(root/"ui-data")
                    accept_fixture_policy(cli)
            if args.dotnet:
                output = root/"bin"
                project = Path(__file__).resolve().parent/"desktop-headless"/"Ufd.Desktop.Headless.csproj"
                subprocess.run([args.dotnet,"build",project,"--no-restore","-c","Release","-o",output,"-warnaserror"],
                               check=True,timeout=120)
                for binary in ("ufd-cli.exe","ufd-inspect.exe") if os.name == "nt" else ("ufd-cli","ufd-inspect"):
                    source = Path(cli[0]) if binary.startswith("ufd-cli") else Path(cli[0]).with_name(binary)
                    if source.exists():
                        shutil.copy2(source,output/binary)
                (Path(cli[2])/"settings.toml").write_text(f'interface_language = "{args.language}"\n',encoding="utf-8")
                subprocess.run([args.dotnet,output/"Ufd.Desktop.Headless.dll","--data-dir",cli[2],"--fixture-url",
                                base+"index.html","--focus-assets"], check=True,timeout=180)
            elif args.ui_only:
                parser.error("--ui-only requires --dotnet")
        print("PASS temporary asset checks complete")


if __name__ == "__main__":
    main()
