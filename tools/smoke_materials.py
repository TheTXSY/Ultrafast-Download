"""Resolve an offline catalogue, then verify actual bytes, tracks and caption timings."""
import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import shutil
import struct
import tempfile
import zipfile

from fixture_policy import accept_fixture_policy
from smoke_focus import command, site


def archive(files):
    out = io.BytesIO()
    with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as bundle:
        for name, body in files.items():
            bundle.writestr(name, body)
    return out.getvalue()


def fixtures(root, ffmpeg):
    weights = json.dumps({"one": {"dtype": "F32", "shape": [1], "data_offsets": [0, 4]}}).encode()
    weights += b" " * (-len(weights) % 8)
    files = {
        "coast.csv": "name,colour\nsea,青瓷\n".encode(),
        "mesh.obj": b"v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n",
        "view.gltf": b'{"asset":{"version":"2.0"},"scene":0,"scenes":[{}]}',
        "one.safetensors": struct.pack("<Q", len(weights)) + weights + struct.pack("<f", 1.),
        "book.zip": archive({"notes.txt": b"Preview test\n"}),
        "photo.svg": b'<svg xmlns="http://www.w3.org/2000/svg"><circle cx="9" cy="8" r="4"/></svg>',
        "readme.md": b"# UFD\n\nLocal fixture.\n",
        "export": b"item,value\nA,1\n",
        "tiny.rs": b'pub const EXAMPLE: &str = "test";\n',
        "serve": b"1\n00:00:00,000 --> 00:00:02,000\nhello\n",
        "download": b"A file behind a link without a suffix.",
        "unknown.ufdraw": b"Opaque original, deliberately no known suffix.\n",
    }
    for name, data in files.items():
        (root/name).write_bytes(data)
    def make(*args):
        command(ffmpeg, "-nostdin", "-v", "error", "-threads", 2, *args, cwd=root)
    make("-f", "lavfi", "-i", "testsrc2=size=192x108:rate=25:duration=3",
         "-f", "lavfi", "-i", "sine=frequency=550:duration=3", "-c:v", "libx264", "-threads", 2,
         "-c:a", "aac", "-g", 25, "-sc_threshold", 0, "short.mp4")
    make("-i", "short.mp4", "-map", "0:v", "-frames:v", 1, "-update", 1, "lazy.png",
         "-map", "0:v", "-frames:v", 1, "-update", 1, "back.jpg",
         "-map", "0:v", "-frames:v", 1, "-c:v", "libwebp", "picture.webp")
    make("-i", "short.mp4", "-c", "copy", "short.mov", "-c", "copy", "short.mkv", "-c", "copy", "short.flv")
    make("-i", "short.mp4", "-vn", "-c:a", "pcm_s16be", "sound.aiff", "-vn", "-c:a", "flac", "sound.flac",
         "-vn", "-c:a", "libopus", "sound.opus", "-vn", "-c:a", "pcm_s16le", "sound.wav")
    make("-i", "short.mp4", "-c:v", "libvpx-vp9", "-threads", 2, "-deadline", "realtime", "-c:a", "libopus", "short.webm")
    return {
        "catalog.html": """<html><head><title>Catalog</title>
            <style>.photo{background-image:url(back.jpg)}</style></head>
            <body><a href='coast.csv'>Data</a><button data-file-url='mesh.obj'>Geometry</button>
            <model-viewer src='view.gltf'></model-viewer><a href='one.safetensors'>Tensor</a>
            <a href='book.zip'>Bundle</a><svg><image href='photo.svg'/></svg>
            <a href='readme.md'>Notes</a><a href='export?filename=items.csv&amp;token=changing'>CSV</a>
            <a href='tiny.rs'>Code</a><a type='application/x-subrip' href='serve'>Text</a>
            <a href='download'>Download</a><a href='unknown.ufdraw' download>Original</a>
            <img data-original='lazy.png'><picture><source srcset='picture.webp 2x'></picture>
            <img data-src='lazy.png'><a href='javascript:void(0)' download='fake.txt'>fake</a>
            <button data-file-url='file:///private.zip'></button>
            <a href='next-page'>Next</a></body></html>"""
    }


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("ufd", type=Path)
    parser.add_argument("--ffmpeg", type=Path, default=shutil.which("ffmpeg"), required=not shutil.which("ffmpeg"))
    parser.add_argument("--scratch", type=Path)
    args = parser.parse_args()
    ffmpeg = args.ffmpeg.resolve(strict=True)
    ffprobe = ffmpeg.with_name("ffprobe" + ffmpeg.suffix)
    os.environ["PATH"] = str(ffmpeg.parent) + os.pathsep + os.environ["PATH"]
    with tempfile.TemporaryDirectory(prefix="materials-", dir=args.scratch) as scratch:
        root = Path(scratch).resolve()
        cli = [str(args.ufd.resolve(strict=True)), "--data-dir", str(root/"data")]
        accept_fixture_policy(cli)
        for name, page in fixtures(root, ffmpeg).items():
            (root/name).write_text(page, encoding="utf-8")
        with site(root) as (base, requests):
            listing = json.loads(command(*cli, "resolve", base + "catalog.html", "--allow-private"))
            files = listing["assets"]
            assert len(files) == 15 and len({it["url"] for it in files}) == 15, files
            assert all(it["url"].startswith(base) for it in files), files
            assert all(r[0] == "catalog.html" for r in requests), requests
            roles = {it.get("context", {}).get("role") for it in files}
            assert {"data", "models", "graphics", "archives", "documents", "source", "subtitles"} <= roles, files
            for it in files:
                name = it["url"].removeprefix(base).split("?")[0]
                expected = (root/name).read_bytes()
                out = root / ("received-" + it["title"])
                command(*cli, "--quiet", "get", it["url"], "--allow-private",
                        "--sha256", hashlib.sha256(expected).hexdigest(), "-o", out)
                assert out.read_bytes() == expected
            print("PASS resolve and byte equality for 15 originals with no speculative payload downloads")

            for filename in ["short.mov", "short.mkv", "short.flv", "short.webm",
                             "sound.aiff", "sound.flac", "sound.opus", "sound.wav"]:
                video = filename.startswith("short")
                dest = root / ("converted-" + filename + (".mp4" if video else ".mp3"))
                command(*cli, "--quiet", "get", base+filename, "--allow-private",
                        "--clip", .5, 1.5, "--export", "video" if video else "audio", "-o", dest)
                meta = json.loads(command(ffprobe, "-v", "error", "-show_entries",
                                          "format=duration:stream=codec_type", "-of", "json", dest))
                assert abs(float(meta["format"]["duration"]) - 1) < .10, (filename,meta)
                tracks = {s["codec_type"] for s in meta["streams"]}
                assert "audio" in tracks and ("video" in tracks) == video, (filename,tracks)
                print("PASS", filename, meta["format"]["duration"])
            for ext, body in {
                "bcc": '{"body":[{"from":8.0,"to":10.0,"content":"Hello"}]}',
                "json3": '{"events":[{"tStartMs":8000,"dDurationMs":2000,"segs":[{"utf8":"He"},{"utf8":"llo"}]}]}',
                "ass": "[Events]\nDialogue: 0,0:00:08.00,0:00:10.00,Default,,0,0,0,,{\\i1}Hello",
                "lrc": "[00:08.00]Hello\n[00:10.00]\n",
                "ttml": "<tt><body><p begin='8s' end='10s'>Hello</p></body></tt>",
                "sbv": "0:00:08.000,0:00:10.000\nHello\n",
                "srt": "1\n00:00:08,000 --> 00:00:10,000\nHello\n",
            }.items():
                filename = "text." + ext
                dest = root / ("copy-" + ext + ".srt")
                (root/filename).write_text(body, encoding="utf-16" if ext == "lrc" else "utf-8")
                command(*cli, "--quiet", "get", base+filename, "--allow-private",
                        "--clip", 9, 11, "--export", "subtitles", "-o", dest)
                assert dest.read_text(encoding="utf-8").splitlines() == [
                    "1", "00:00:00,000 --> 00:00:01,000", "Hello", ""], ext
                print("PASS", ext, "to retimed SRT")
        assert not any(p.is_file() for p in (root/"data"/"staging").rglob("*"))


if __name__ == "__main__":
    main()
