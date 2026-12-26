"""Build a signed portable component update from two clean unpacked official builds."""
import argparse
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import shutil
import stat
from sign_web_catalog import Ed25519PrivateKey, dpapi, keyfile


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def inventory(root):
    files = {}
    manifest = root / "SHA256SUMS"
    for line in manifest.read_text("utf-8-sig").splitlines() + [digest(manifest) + "  SHA256SUMS"]:
        sha, name = line.split("  ", 1)
        path = root / name
        parts = PurePosixPath(name).parts
        if (not parts or any(not re.fullmatch(r"[a-zA-Z0-9_+-][a-zA-Z0-9._+ -]*", s)
                             or s.lower() == "ufd files" for s in parts)
                or path.resolve() != path.absolute() or root not in path.resolve().parents
                or name in files or digest(path) != sha):
            raise ValueError("Invalid package member: " + name)
        files[name] = dict(path=name, size=path.stat().st_size, sha256=sha,
                           executable=bool(path.stat().st_mode & stat.S_IXUSR))
    if any(f.is_symlink() or (f.is_file() and f.relative_to(root).as_posix() not in files)
           for f in root.rglob("*")):
        raise ValueError("Select clean packages without profiles or unlisted files")
    return files


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("previous", type=Path)
    parser.add_argument("target", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--platform", required=True, choices=["windows-x86_64", "linux-x86_64",
                        "linux-aarch64", "macos-aarch64", "macos-x86_64"])
    parser.add_argument("--revision", type=int, required=True)
    args = parser.parse_args()
    old, new = args.previous.resolve(), args.target.resolve()
    versions = [json.loads((p / "sbom.cdx.json").read_bytes())["metadata"]["component"]["version"]
                for p in (old, new)]
    if any(not re.fullmatch(r"\d+\.\d+\.\d+", v) for v in versions) or args.revision < 1:
        raise ValueError("Invalid version or revision")
    base = inventory(old)
    files = inventory(new)
    expected = "ufd-cli.exe" if args.platform.startswith("windows") else "ufd-cli"
    if expected not in files or expected not in base:
        raise ValueError("Missing CLI for selected platform")
    if os.name == "nt" and not args.platform.startswith("windows"):
        for name, entry in files.items():
            # Zip extraction on NTFS loses POSIX modes. Only known launchers need +x.
            entry["executable"] = name in ("ufd-cli", "UFD", "UFD.app/Contents/MacOS/Launcher",
                                           "UFD.app/Contents/Resources/UFD","UFD.app/Contents/Resources/ufd-cli")
    changes = [n for n, f in files.items() if f["sha256"] != base.get(n,{}).get("sha256")]
    if not changes:
        raise ValueError("No changed files")
    if any(p in args.output.resolve().parents or p == args.output.resolve() for p in [old,new]):
        raise ValueError("Choose a separate output directory")
    key = Ed25519PrivateKey.from_private_bytes(dpapi(keyfile.read_bytes(), False))
    if key.public_key().public_bytes_raw().hex() not in Path("src/engine/marketplace.rs").read_text("utf8"):
        raise ValueError("Wrong signing key")
    body = json.dumps(dict(base=versions[0],target=versions[1],platform=args.platform,
                           revision=args.revision,files=list(files.values())),separators=(",",":"))
    signature = key.sign(b"ufd.portable.components.v1\0" + body.encode()).hex()
    args.output.mkdir(parents=True,exist_ok=True)
    objects = args.output / versions[0] / "objects"
    objects.mkdir(parents=True,exist_ok=True)
    for name in changes:
        sha = files[name]["sha256"]
        payload = objects / sha
        if not payload.exists():
            with (new/name).open("rb") as inp, payload.open("xb") as out:
                shutil.copyfileobj(inp, out)
        if digest(payload) != sha:
            raise ValueError("Object hash mismatch")
    path = args.output / versions[0] / (args.platform + ".json")
    path.parent.mkdir(exist_ok=True)
    with path.open("x",encoding="utf8",newline="\n") as f:
        json.dump(dict(body=body,signature=signature),f)
    print(len(changes), "changed components out of",len(files), "manifest",path)


if __name__ == "__main__":
    main()
