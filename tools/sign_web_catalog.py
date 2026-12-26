"""Offline maintainer utility. Run from the repo root on Windows with cryptography installed."""
import argparse
import ctypes as ct
import hashlib
import json
from pathlib import Path

from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

root = Path("Plugins")
keyfile = Path(".ufd-publish/plugin-signing.dpapi")


class Blob(ct.Structure):
    _fields_ = [("size", ct.c_ulong), ("data", ct.c_void_p)]


def dpapi(data, protect):
    source, result = Blob(len(data), ct.cast(ct.c_char_p(data), ct.c_void_p)), Blob()
    crypt = ct.windll.crypt32
    transform = crypt.CryptProtectData if protect else crypt.CryptUnprotectData
    if not transform(ct.byref(source), None, None, None, None, 1, ct.byref(result)):
        raise ct.WinError()
    try:
        return ct.string_at(result.data, result.size)
    finally:
        ct.windll.kernel32.LocalFree(ct.c_void_p(result.data))


def main():
    cli = argparse.ArgumentParser()
    cli.add_argument("--init", action="store_true", help="Create a new current-user signing key once")
    cli.add_argument("--revision", type=int, required=True)
    cli.add_argument("--patches", action="store_true", help="Build the 0.6.2+ catalog with declarative patches")
    cli.add_argument("--extensions", action="store_true", help="Build the 0.7.0+ catalog, including patches")
    args = cli.parse_args()
    if args.init:
        with keyfile.open("xb") as f:
            f.write(dpapi(Ed25519PrivateKey.generate().private_bytes_raw(), True))
    key = Ed25519PrivateKey.from_private_bytes(dpapi(keyfile.read_bytes(), False))
    public = key.public_key().public_bytes_raw().hex()
    print("Pinned public key", public)
    if not args.init and public not in Path("src/engine/marketplace.rs").read_text("utf-8"):
        raise ValueError("Wrong signing key")
    catalog = root / ("catalog-v3.json" if args.extensions else "catalog-v2.json" if args.patches else "catalog.json")
    if catalog.exists() and json.loads(catalog.read_bytes())["revision"] >= args.revision:
        raise ValueError("Advance the revision")
    entries = []
    for name, title, version in [("adblock", "AdBlock", "1.0.0"), ("metrics", "Metrics", "1.0.0")]:
        path = root / name / (version + ".json")
        data = path.read_bytes().replace(b"\r\n", b"\n")
        json.loads(data)
        path.write_bytes(data)
        entries.append(dict(id=name, name=title, version=version, api=1, os="windows", arch="any",
                            minimum="0.6.1", before="1.0.0", permission="web.filter-host",
                            size=len(data), sha256=hashlib.sha256(data).hexdigest()))
    if args.patches or args.extensions:
        packs = json.loads((root / "packs.json").read_bytes())
        if args.extensions:
            packs.extend(json.loads((root / "extensions.json").read_bytes()))
        for pack in packs:
            if pack["permission"] not in ("site.assets", "ui.language", "discovery.extract"):
                raise ValueError("Unsupported patch permission")
            path = root / pack["id"] / (pack["version"] + ".json")
            if root.resolve() not in path.resolve().parents:
                raise ValueError("Unexpected pack path")
            data = path.read_bytes().replace(b"\r\n", b"\n")
            json.loads(data)
            entries.append(dict(**pack, api=1, os="any", arch="any", minimum="0.7.0" if pack["permission"] == "discovery.extract" else "0.6.2",
                                before="1.0.0",size=len(data), sha256=hashlib.sha256(data).hexdigest()))
    data = (json.dumps(dict(revision=args.revision, plugins=entries), indent=2, ensure_ascii=False) + "\n").encode()
    catalog.write_bytes(data)
    catalog.with_suffix(".sig").write_bytes(key.sign(data).hex().encode() + b"\n")


if __name__ == "__main__":
    main()
