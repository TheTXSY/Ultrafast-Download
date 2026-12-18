"""Assemble and exercise the Unix distribution from a clean tag build."""
import hashlib
import json
import os
from pathlib import Path
import plistlib
import struct
import subprocess
import sys
import tempfile
import time

MAC = sys.platform == "darwin"
OUT = Path("output").resolve()
VERSION = os.environ["RELEASE_TAG"].removeprefix("v")
CLI = "ufd-cli"


def run(*args, **kwargs):
    return subprocess.run(args, check=True, timeout=120, **kwargs)


def digest(path):
    with path.open("rb") as stream:
        sha = hashlib.sha256()
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            sha.update(block)
        return sha.hexdigest()


def verify(root):
    for line in (root / "SHA256SUMS").read_text().splitlines():
        expected, name = line.split("  ", 1)
        if digest(root / name) != expected:
            raise ValueError(name)


def mac_bundle(root):
    app = root / "UFD.app"
    contents = app / "Contents"
    binary = contents / "MacOS"
    binary.mkdir(parents=True)
    res = contents / "Resources"
    res.mkdir()
    for item in list(root.iterdir()):
        if item.name in ("UFD", CLI, "browser-extension") or item.suffix == ".dylib":
            item.rename(res / item.name)
    for item in res.iterdir():
        if item.is_file():
            run("codesign", "--force", "--sign", "-", item)
    run("clang", "-Wall", "-Werror", "tools/mac-launcher.c", "-o", binary / "Launcher")
    (root / CLI).write_text("""#!/bin/sh
core="$(dirname "$0")/UFD.app/Contents/Resources/ufd-cli"
for arg do
    case "$arg" in
        --data-dir|--data-dir=*) exec "$core" "$@" ;;
        --) break ;;
    esac
done
exec "$core" --data-dir "$HOME/Library/Application Support/UFD/UFD Files" "$@"
""")
    (root / CLI).chmod(0o755)
    # The extension already ships a 128px PNG, the native ic07 icon size.
    png = (res / "browser-extension/gauge.png").read_bytes()
    if png[:8] != b"\x89PNG\r\n\x1a\n" or struct.unpack(">II", png[16:24]) != (128, 128):
        raise ValueError("Expected the UFD 128x128 gauge icon")
    (res / "UFD.icns").write_bytes(struct.pack(">4sI4sI", b"icns", len(png) + 16,
                                               b"ic07", len(png) + 8) + png)
    info = dict(CFBundleName="UFD", CFBundleDisplayName="Ultrafast Download",
                CFBundleIconFile="UFD.icns",
                CFBundleIdentifier="com.github.TheTXSY.UltrafastDownload",
                CFBundleExecutable="Launcher", CFBundlePackageType="APPL",
                CFBundleShortVersionString=VERSION, CFBundleVersion=VERSION,
                NSHighResolutionCapable=True)
    with (contents / "Info.plist").open("wb") as stream:
        plistlib.dump(info, stream)
    run("codesign", "--force", "--sign", "-", app)


def build():
    OUT.mkdir()
    archive, = Path("release-src/dist").glob("UFD-*.zip")
    with tempfile.TemporaryDirectory() as tmp:
        run("unzip", "-q", archive, "-d", tmp)
        root = Path(tmp) / archive.stem
        verify(root)
        (root / "WebView2Loader.dll").unlink(missing_ok=True)
        # Keep the tag's own README when it ships an older set of policy files.
        if (root / "USAGE-POLICY.en.md").is_file():
            (root / "README.md").write_bytes(Path("README.md").read_bytes())
        for name in ("UFD", CLI):
            (root / name).chmod(0o755)
        if MAC:
            mac_bundle(root)
        guide = ("Open UFD.app. The app is ad-hoc signed and not notarized.\n"
                 "Data: ~/Library/Application Support/UFD/UFD Files\n"
                 "Extension: UFD.app/Contents/Resources/browser-extension\n" if MAC else
                 "Run ./UFD in a writable folder on an X11 or XWayland desktop.\n"
                 "Data: ./UFD Files\nExtension: ./browser-extension\n")
        (root / "START.txt").write_text(guide + "CLI: ./ufd-cli --help\n"
            "The integrated WebView2 page picker requires Windows.\n")
        manifest = root / "SHA256SUMS"
        manifest.write_text("".join(f"{digest(p)}  {p.relative_to(root)}\n"
                                    for p in sorted(root.rglob("*")) if p.is_file() and p != manifest))
        if MAC:
            run("zip", "-qr", OUT / archive.name, root.name, cwd=tmp)
        else:
            run("tar", "-czf", OUT / (root.name + ".tar.gz"), root.name, cwd=tmp)


def test():
    archive, = OUT.iterdir()
    with tempfile.TemporaryDirectory(prefix="UFD test ") as tmp:
        if MAC:
            run("unzip", "-q", archive, "-d", tmp)
        else:
            run("tar", "-xzf", archive, "-C", tmp)
        root, = Path(tmp).glob("UFD-*")
        verify(root)
        if MAC:
            run("codesign", "--verify", "--deep", "--strict", root / "UFD.app")
        env = dict(os.environ, HOME=tmp)
        version = run(root / CLI, "--version", env=env, capture_output=True, text=True)
        if version.stdout.strip().split()[-1] != VERSION:
            raise RuntimeError(version.stdout)
        # Exercise the actual bundled CLI, including the macOS wrapper.
        if tuple(map(int, VERSION.split("."))) >= (0, 5, 0):
            run(sys.executable, "-B", "tools/smoke_security.py", "--ufd", root / CLI,
                "--scratch", tmp, env=env)
        custom = Path(tmp) / "custom state"
        reply = run(root / CLI, "--data-dir", custom, "desktop-session", env=env, text=True,
                    input='{"op":"init","id":1}\n', stdout=subprocess.PIPE)
        state = json.loads(reply.stdout.splitlines()[0])["value"]
        if not state["policy"] or not custom.samefile(state["root"]):
            raise RuntimeError("Invalid desktop init response")
        gui = root / ("UFD.app/Contents/MacOS/Launcher" if MAC else "UFD")
        proc = subprocess.Popen([gui], env=env)
        try:
            for _ in range(60):
                if proc.poll() is not None:
                    raise RuntimeError(f"GUI exited with {proc.returncode}")
                children = subprocess.run(["pgrep", "-P", str(proc.pid), "-f", "ufd-cli.*desktop-session"],
                                          capture_output=True, text=True)
                if children.returncode == 0:
                    time.sleep(5)
                    os.kill(int(children.stdout.strip()), 0)
                    if proc.poll() is None:
                        break
                time.sleep(0.5)
            else:
                raise RuntimeError("Window failed to start the Rust core")
        finally:
            proc.terminate()
            proc.wait(timeout=10)
    print(digest(archive), archive.name)


if __name__ == "__main__":
    {"build": build, "test": test}[sys.argv[1]]()
