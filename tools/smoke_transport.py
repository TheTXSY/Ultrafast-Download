"""Opt-in SFTP and HTTP/3 fixtures for the feature-enabled curl component."""

import argparse
import asyncio
import contextlib
import datetime
import hashlib
import ipaddress
import json
import os
import pathlib
import shutil
import socket
import subprocess
from policy_fixture import policy_version
import sys
import tempfile
import threading
import time


CONTENT = b"UFD loopback transport fixture\n" * 1800


def command(*args, env=None):
    result = subprocess.run(args, text=True, encoding="utf-8", errors="replace", capture_output=True, timeout=40, env=env)
    if result.returncode:
        raise RuntimeError(result.stdout + result.stderr)
    return result.stdout


@contextlib.contextmanager
def sftp_fixture(trust):
    import paramiko

    client = paramiko.RSAKey.generate(2048)
    host = paramiko.RSAKey.generate(2048)
    client.write_private_key_file(str(trust / "sftp.key"))

    class Auth(paramiko.ServerInterface):
        def check_auth_publickey(self, username, key):
            return paramiko.AUTH_SUCCESSFUL if username == "ufd" and key == client else paramiko.AUTH_FAILED

        def get_allowed_auths(self, _username):
            return "publickey"

        def check_channel_request(self, kind, _identifier):
            return paramiko.OPEN_SUCCEEDED if kind == "session" else paramiko.OPEN_FAILED_ADMINISTRATIVELY_PROHIBITED

    class FixtureFile(paramiko.SFTPHandle):
        def read(self, offset, length):
            return CONTENT[offset : offset + length]

        def stat(self):
            attributes = paramiko.SFTPAttributes()
            attributes.st_size = len(CONTENT)
            attributes.st_mode = 0o100444
            return attributes

    class FixtureSftp(paramiko.SFTPServerInterface):
        def stat(self, path):
            return FixtureFile().stat() if path == "/fixture.bin" else paramiko.SFTP_NO_SUCH_FILE

        lstat = stat

        def open(self, path, flags, _attr):
            if path != "/fixture.bin":
                return paramiko.SFTP_NO_SUCH_FILE
            if flags & (os.O_WRONLY | os.O_RDWR | os.O_CREAT):
                return paramiko.SFTP_PERMISSION_DENIED
            return FixtureFile()

    stop = threading.Event()
    with socket.create_server(("127.0.0.1", 0)) as listener:
        listener.settimeout(0.4)
        port = listener.getsockname()[1]
        (trust / "known_hosts").write_text(f"[127.0.0.1]:{port} {host.get_name()} {host.get_base64()}\n", encoding="ascii")

        def worker():
            while not stop.is_set():
                try:
                    connection, _peer = listener.accept()
                except TimeoutError:
                    continue
                with paramiko.Transport(connection) as transport:
                    transport.add_server_key(host)
                    transport.set_subsystem_handler("sftp", paramiko.SFTPServer, FixtureSftp)
                    transport.start_server(server=Auth())
                    while transport.is_active() and not stop.is_set():
                        time.sleep(0.02)

        thread = threading.Thread(target=worker, daemon=True)
        thread.start()
        try:
            yield f"sftp://ufd@127.0.0.1:{port}/fixture.bin"
        finally:
            stop.set()
            thread.join(timeout=2)


async def http3_fixture(directory, download):
    from aioquic.asyncio import QuicConnectionProtocol, serve
    from aioquic.h3.connection import H3_ALPN, H3Connection
    from aioquic.h3.events import HeadersReceived
    from aioquic.quic.configuration import QuicConfiguration
    from cryptography import x509
    from cryptography.hazmat.primitives import hashes, serialization
    from cryptography.hazmat.primitives.asymmetric import rsa
    from cryptography.x509.oid import NameOID

    class FixtureH3(QuicConnectionProtocol):
        def __init__(self, *args, **kwargs):
            super().__init__(*args, **kwargs)
            self.http = H3Connection(self._quic)

        def quic_event_received(self, event):
            for packet in self.http.handle_event(event):
                if isinstance(packet, HeadersReceived):
                    self.http.send_headers(packet.stream_id, [(b":status", b"200"), (b"content-type", b"application/octet-stream"), (b"content-length", str(len(CONTENT)).encode())])
                    self.http.send_data(packet.stream_id, CONTENT, end_stream=True)
                    self.transmit()

    key = rsa.generate_private_key(public_exponent=65537, key_size=2048)
    name = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, "UFD loopback fixture")])
    now = datetime.datetime.now(datetime.timezone.utc)
    cert = (x509.CertificateBuilder().subject_name(name).issuer_name(name).public_key(key.public_key())
            .serial_number(x509.random_serial_number()).not_valid_before(now - datetime.timedelta(minutes=5))
            .not_valid_after(now + datetime.timedelta(days=1)).add_extension(x509.BasicConstraints(ca=True, path_length=None), critical=True)
            .add_extension(x509.SubjectAlternativeName([x509.IPAddress(ipaddress.ip_address("127.0.0.1"))]), critical=False)
            .sign(key, hashes.SHA256()))
    pem = directory / "fixture.pem"
    private = directory / "fixture.key"
    pem.write_bytes(cert.public_bytes(serialization.Encoding.PEM))
    private.write_bytes(key.private_bytes(serialization.Encoding.PEM, serialization.PrivateFormat.PKCS8, serialization.NoEncryption()))
    config = QuicConfiguration(is_client=False, alpn_protocols=H3_ALPN)
    config.load_cert_chain(str(pem), str(private))
    server = await serve("127.0.0.1", 0, configuration=config, create_protocol=FixtureH3)
    try:
        port = server._transport.get_extra_info("sockname")[1]
        env = dict(os.environ, CURL_CA_BUNDLE=str(pem))
        await asyncio.to_thread(download, f"https://127.0.0.1:{port}/fixture.bin", "http3.bin", "--http3", env=env)
    finally:
        server.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=pathlib.Path)
    parser.add_argument("curl", type=pathlib.Path)
    parser.add_argument("--python-deps", type=pathlib.Path)
    args = parser.parse_args()
    if args.python_deps:
        sys.path.insert(0, str(args.python_deps.resolve(strict=True)))
    exe = args.exe.resolve(strict=True)
    curl = args.curl.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="ufd-transport-") as directory:
        directory = pathlib.Path(directory)
        data = directory / "UFD Files"
        launcher = [str(exe), "--data-dir", str(data), "--quiet"]
        command(*launcher, "policy", "accept", "--version", policy_version(command(*launcher, "policy", "show")))
        target = data / "components" / curl.name
        try:
            target.hardlink_to(curl)
        except OSError:
            shutil.copyfile(curl, target)

        def download(url, name, *options, env=None):
            output = directory / name
            result = json.loads(command(*launcher, "get", url, "--allow-private", "--output", str(output), "--sha256", hashlib.sha256(CONTENT).hexdigest(), *options, env=env))
            assert result[0]["phase"] == "complete"
            assert output.read_bytes() == CONTENT

        with sftp_fixture(data / "trust") as url:
            download(url, "sftp.bin")
        asyncio.run(http3_fixture(directory, download))
        print(json.dumps({"authenticated SFTP": len(CONTENT), "HTTP/3 over QUIC with certificate verification": len(CONTENT)}, indent=2))


if __name__ == "__main__":
    main()
