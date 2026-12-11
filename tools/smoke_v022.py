"""Exercise BEP 52 peers, magnets, Web Seeds and verification using owned local data."""
from collections import Counter
import argparse
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import os
from pathlib import Path
import socketserver
import struct
import subprocess
from policy_fixture import policy_version
import sys
import tempfile
from threading import Thread
import time
from urllib.parse import quote
from zipfile import ZipFile

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
from smoke_components import bencode


BLOCK = 16384
PIECE = 2 * BLOCK
FILES = {b"a.bin": bytes(range(251)) * 300, b"b.bin": b"only the bytes of this file\n" * 115}


def sha(data):
    return hashlib.sha256(data).digest()


def merkle(hashes, width):
    hashes += [bytes(32)] * (width - len(hashes))
    while len(hashes) > 1:
        hashes = [sha(a + b) for a, b in zip(hashes[::2], hashes[1::2])]
    return hashes[0]


def pieces(data):
    return [data[i:i + PIECE] for i in range(0, len(data), PIECE)]


def hashes(data):
    return [sha(data[i:i + BLOCK]) for i in range(0, len(data), BLOCK)]


LAYERS = {}
TREE = {}
WIRE = []
for name, data in FILES.items():
    leaves = hashes(data)
    root = merkle(leaves.copy(), 1 << (len(leaves) - 1).bit_length())
    TREE[name] = {b"": {b"length": len(data), b"pieces root": root}}
    WIRE.extend(pieces(data))
    if len(data) > PIECE:
        LAYERS[root] = b"".join(merkle(hashes(part), 2) for part in pieces(data))

INFO = {b"file tree": TREE, b"meta version": 2, b"name": b"bundle", b"piece length": PIECE}
METADATA = bencode(INFO)
INFO_HASH = sha(METADATA)
COUNT = Counter()


class Peer(socketserver.StreamRequestHandler):
    def frame(self, data):
        self.wfile.write(struct.pack(">I", len(data)) + data)

    def handle(self):
        self.request.settimeout(8)
        try:
            header = self.rfile.read(68)
            if len(header) != 68 or header[:20] != b"\x13BitTorrent protocol" or header[28:48] != INFO_HASH[:20]:
                return
            self.wfile.write(header[:20] + b"\0" * 5 + b"\x10\0\x04" + INFO_HASH[:20] + b"-UFSEED-000000000001")
            self.frame(b"\x05" + bytes([0xf0]))
            self.frame(b"\x14\0" + bencode({b"m": {b"ut_metadata": 7}, b"metadata_size": len(METADATA)}))
            while prefix := self.rfile.read(4):
                if len(prefix) != 4:
                    break
                length, = struct.unpack(">I", prefix)
                if not 0 < length <= 65536:
                    break
                data = self.rfile.read(length)
                if data[:2] == b"\x14\x07":
                    assert data[2:] == b"d8:msg_typei0e5:piecei0ee"
                    COUNT["metadata"] += 1
                    self.frame(b"\x14\x01" + bencode({b"msg_type": 1, b"piece": 0, b"total_size": len(METADATA)}) + METADATA)
                elif data[:1] == b"\x15":
                    root = data[1:33]
                    assert struct.unpack(">IIII", data[33:]) == (1, 0, 4, 1)
                    COUNT["hashes"] += 1
                    self.frame(b"\x16" + data[1:] + LAYERS[root] + sha(bytes(64)))
                elif data == b"\x02":
                    self.frame(b"\x01")
                elif data[:1] == b"\x06":
                    index, offset, size = struct.unpack(">III", data[1:])
                    block = WIRE[index][offset:offset + size]
                    assert len(block) == size
                    COUNT["piece"] += 1
                    COUNT[(self.server.server_address[1], index)] += 1
                    self.frame(b"\x07" + data[1:9] + (bytes(size) if self.server.corrupt == index else block))
        except (OSError, TimeoutError):
            pass


class Site(BaseHTTPRequestHandler):
    def log_message(self, *_args):
        pass

    def do_GET(self):
        if self.path.startswith("/tracker?"):
            assert quote(INFO_HASH[:20], safe="").lower() in self.path.lower(), self.path
            body = bencode({b"interval": 30, b"peers": bytes([127, 0, 0, 1]) + self.server.peer_port.to_bytes(2, "big")})
        elif self.path in ("/seed/bundle/a.bin", "/seed/bundle/b.bin"):
            body = FILES[self.path.rsplit("/", 1)[-1].encode()]
        else:
            self.send_error(404)
            return
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("ufd", type=Path)
    parser.add_argument("--scratch", type=Path)
    parser.add_argument("--interop", action="store_true", help="also run against Rasterbar libtorrent")
    opt = parser.parse_args()
    exe = opt.ufd.resolve(strict=True)
    with (
        tempfile.TemporaryDirectory(prefix="ufd-v022-", dir=opt.scratch) as temp,
        socketserver.ThreadingTCPServer(("127.0.0.1", 0), Peer) as good,
        socketserver.ThreadingTCPServer(("127.0.0.1", 0), Peer) as bad,
        ThreadingHTTPServer(("127.0.0.1", 0), Site) as site,
    ):
        good.corrupt = None
        bad.corrupt = 1
        site.peer_port = good.server_address[1]
        for server in (good, bad, site):
            server.daemon_threads = True
            Thread(target=server.serve_forever, daemon=True).start()
        root = Path(temp)
        cli = [str(exe), "--quiet", "--data-dir", str(root / "app")]
        env = os.environ.copy()
        env["PATH"] = os.path.join(os.environ.get("SystemRoot", ""), "System32") if os.name == "nt" else "/nonexistent"
        version = policy_version(subprocess.check_output(cli + ["policy", "show"], encoding="utf-8", env=env))
        subprocess.run(cli + ["policy", "accept", "--version", version], check=True, env=env)

        def get(source, name, expected_error=None):
            dest = root / (name + ".zip")
            result = subprocess.run(cli + ["get", str(source), "--allow-private", "--allow-peer-upload", "--output", str(dest)],
                                    env=env, capture_output=True, timeout=28)
            if expected_error:
                assert result.returncode and expected_error in result.stderr and not dest.exists(), result.stderr
                return
            assert result.returncode == 0, result.stderr.decode(errors="replace")
            with ZipFile(dest) as archive:
                assert {n.encode(): archive.read(n) for n in archive.namelist()} == FILES

        try:
            base = f"http://127.0.0.1:{site.server_port}"
            torrent = root / "fixture.torrent"
            torrent.write_bytes(bencode({b"announce": (base + "/tracker").encode(), b"info": INFO, b"piece layers": LAYERS}))
            get(torrent, "torrent")
            prefix = "magnet:?xt=urn:btmh:1220" + INFO_HASH.hex()
            get(f"{prefix}&x.pe=127.0.0.1:{site.peer_port}", "magnet")
            assert COUNT["metadata"] and COUNT["hashes"] and COUNT["piece"]
            repaired_source = f"{prefix}&x.pe=127.0.0.1:{bad.server_address[1]}"
            get(repaired_source, "corrupted", b"piece checksum mismatch")
            previous_blocks = COUNT[(bad.server_address[1], 0)]
            assert previous_blocks == 2
            bad.corrupt = None
            get(repaired_source, "corrupted")
            assert COUNT[(bad.server_address[1], 0)] == previous_blocks
            torrent.write_bytes(bencode({b"info": INFO, b"piece layers": {key: bytes(len(value)) for key, value in LAYERS.items()}}))
            get(torrent, "bad-layer", b"piece layer checksum mismatch")
            before = COUNT.copy()
            torrent.write_bytes(bencode({b"info": INFO, b"piece layers": LAYERS, b"url-list": [(base + "/seed/").encode()]}))
            get(torrent, "web-seed")
            assert before == COUNT
            print("PASS BitTorrent v2 .torrent, btmh Magnet metadata and hash exchange, Web Seed, and corruption rejection")
            if opt.interop:
                import libtorrent as lt
                torrent.write_bytes(bencode({b"announce": (base + "/tracker").encode(), b"info": INFO, b"piece layers": LAYERS}))
                seeded = root / "seeded"
                (seeded / "bundle").mkdir(parents=True)
                for name, payload in FILES.items():
                    (seeded / "bundle" / name.decode()).write_bytes(payload)
                session = lt.session({"listen_interfaces": "127.0.0.1:0", "enable_dht": False,
                                      "enable_lsd": False, "enable_upnp": False, "enable_natpmp": False})
                params = lt.load_torrent_file(str(torrent))
                params.save_path = str(seeded)
                params.trackers = []
                params.flags &= ~(lt.torrent_flags.paused | lt.torrent_flags.auto_managed)
                handle = session.add_torrent(params)
                for _ in range(100):
                    if session.listen_port() and handle.status().is_seeding:
                        break
                    time.sleep(0.05)
                assert session.listen_port() and handle.status().is_seeding, str(handle.status().errc)
                site.peer_port = session.listen_port()
                get(torrent, "libtorrent-torrent")
                get(f"{prefix}&x.pe=127.0.0.1:{site.peer_port}", "libtorrent-magnet")
                session.remove_torrent(handle)
                del handle, session
                print("PASS .torrent and btmh Magnet interoperability with Rasterbar libtorrent", lt.version)
        finally:
            for server in (good, bad, site):
                server.shutdown()


if __name__ == "__main__":
    main()
