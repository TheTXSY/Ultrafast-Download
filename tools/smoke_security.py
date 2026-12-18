"""Exercise security decisions through the packaged CLI using harmless local media."""
import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import wave
import zipfile
import threading
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from functools import partial
from concurrent.futures import ThreadPoolExecutor


class Streaming(io.BytesIO):
    """Make zipfile produce the data descriptor used on non-seekable outputs."""

    def seek(self, *args):
        raise io.UnsupportedOperation()


def check_usage_policy(exe, store, cli):
    """Use only the disposable test store. Reading a policy must never accept it."""
    receipt = store / "consent.json"
    packaged = (exe.parent / "SHA256SUMS").is_file()
    policy_dir = exe.parent if packaged else Path(__file__).resolve().parents[1]
    if packaged and (policy_dir / "USAGE-POLICY.md").read_text(encoding="utf-8").splitlines()[0].endswith(" v3"):
        # The portable workflow can build a previous release tag from a newer checkout.
        assert cli("policy", "show").splitlines()[0].endswith(" v3")
        cli("policy", "accept", "--version", "3")
        return
    documents = []
    for language, suffix in [("zh-CN", ""), ("en", ".en"), ("fr", ".fr")]:
        filename = f"USAGE-POLICY{suffix}.md"
        source = (policy_dir / filename).read_text(encoding="utf-8")
        documents.append(source)
        text = cli("policy", "show", "--language", language)
        summary = cli("policy", "show", "--summary", "--language", language)
        assert text.rstrip() == source.rstrip() and text.splitlines()[0].endswith(" v4")
        assert summary.rstrip() == text[:text.rindex("\n## ")].rstrip()
        assert summary.count("\n**") == 5 and text.count("\n### ") == 15
    assert cli("policy", "show").rstrip() == documents[0].rstrip()
    assert not receipt.exists()
    digest = hashlib.sha256("\0".join(documents).encode()).hexdigest()

    def request(op, **args):
        reply = subprocess.run([exe, "--data-dir", store, "desktop-session"],
                               input=json.dumps({"id": 1, "op": op, **args}) + "\n",
                               capture_output=True, encoding="utf-8", check=True, timeout=20)
        return json.loads(reply.stdout.splitlines()[0])

    initial = request("init")["value"]
    assert not initial["accepted"] and not initial["policyChanged"]
    assert initial["policyHash"] == digest and initial["version"] == "4"
    old = json.dumps({"sha256": digest, "version": "3", "accepted_at": 1}).encode()
    receipt.write_bytes(old)
    assert request("init")["value"]["policyChanged"]
    cli("policy", "accept", "--version", "3", expected=1)
    assert "error" in request("accept", version="4")
    assert "error" in request("accept", version="4", policyHash="0" * 64)
    assert "error" in request("accept", version="3", policyHash=digest)
    assert "usage policy v4" in request("components")["error"]
    out = store / "Downloads" / "not-started.bin"
    for task in [["get", "http://127.0.0.1:1/file", "--allow-private", "--output", out],
                 ["resolve", "http://127.0.0.1:1/page", "--allow-private"]]:
        result = subprocess.run([exe, "--data-dir", store, *task], capture_output=True,
                                encoding="utf-8", timeout=15)
        assert result.returncode == 1 and "usage policy v4" in result.stderr, result
    assert not out.exists() and not json.loads(cli("jobs"))
    assert receipt.read_bytes() == old
    cli("policy", "accept", "--version", "4")
    accepted = json.loads(receipt.read_bytes())
    assert accepted["version"] == "4" and accepted["sha256"] == digest and accepted["accepted_at"] > 0
    assert request("init")["value"]["accepted"]
    receipt.write_text(json.dumps({**accepted, "sha256": "f" * 64}), encoding="utf-8")
    assert not request("init")["value"]["accepted"]
    assert "error" in request("components")
    assert "value" in request("accept", version="4", policyHash=digest)
    assert request("init")["value"]["accepted"]
    print("PASS all policy texts, summary, digest, previous version, blocked actions and explicit acceptance")


def check_content_delivery(root, store, cli):
    """Keep URL, name and size constant. Only the harmless file contents change."""
    public = root / "content"
    public.mkdir()
    sample = public / "notes.txt"
    server = ThreadingHTTPServer(("127.0.0.1", 0), partial(SimpleHTTPRequestHandler, directory=public))
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    original = b"Class notes for today"
    blocked = {}
    try:
        url = f"http://127.0.0.1:{server.server_port}/notes.txt"
        for index, (data, hold) in enumerate([
            (original, False),
            (b"[InternetShortcut]\r\n; No destination", True),
            (b"\x00asmClass notes, no code", True),
            (b"Class notes mention [InternetShortcut].", False),
            (original, False),
        ]):
            sample.write_bytes(data.ljust(63, b" "))
            out = root / f"round {index}" / sample.name
            out.parent.mkdir()
            item, = json.loads(cli("get", url, "--allow-private", "--output", out,
                                   expected=2 if hold else 0))
            assert item["phase"] == ("quarantined" if hold else "complete"), item
            isolated = store / "quarantine" / (item["id"] + ".blocked")
            assert out.exists() != hold and isolated.exists() == hold
            assert (isolated if hold else out).read_bytes() == sample.read_bytes()
            if hold:
                blocked[item["id"]] = (isolated, sample.read_bytes())
        restored = {j["id"]: j["phase"] for j in json.loads(cli("jobs"))}
        assert len(blocked) == 2
        for key, (path, data) in blocked.items():
            assert restored[key] == "quarantined" and path.read_bytes() == data
    finally:
        server.shutdown()
        server.server_close()
        thread.join()
    print("PASS same-name content checks, quarantine persistence and ordinary text controls")


def check_archive_delivery(root, store, cli):
    public = root / "fixtures"
    public.mkdir()
    server = ThreadingHTTPServer(("127.0.0.1", 0), partial(SimpleHTTPRequestHandler, directory=public))
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        for name, count, data, blocked in [
            ("ordinary", 1, b"lecture notes", False),
            ("disguised", 1, b"\x7fELF harmless test marker", True),
            ("mismatch", 1, b"lecture notes", True),
            ("limited", 129, b"lecture notes", False),
            ("at-limit", 8192, b"lesson notes", False),
            ("over-limit", 8193, b"lesson notes", True),
            ("streaming", 1, b"plain lesson", False),
            ("stream64", 1, b"plain lesson", False),
            ("descriptor", 1, b"plain lesson", True),
            ("duplicate", 2, b"same destination", True),
            ("shortcut", 1, b"[InternetShortcut]\n", True),
            ("mixed", 1, b"regular text", True),
            ("false-positive", 1, b"MZ is a pair of letters", False),
        ]:
            archive = public / (name + ".zip")
            buffer = Streaming() if name in ("streaming", "stream64", "descriptor") else io.BytesIO()
            with zipfile.ZipFile(buffer, "w", zipfile.ZIP_DEFLATED) as z:
                for i in range(count):
                    member = f"notes{i}.txt"
                    if name == "duplicate":
                        member = ("dir/notes.txt", "dir/NOTES.txt")[i]
                    elif name == "mixed":
                        member = "notes.pdf (2).lnk"
                    with z.open(member, "w", force_zip64=name == "stream64") as item:
                        item.write(data)
            blob = bytearray(buffer.getvalue())
            if name == "mismatch":
                blob[30] ^= 1
            if name == "descriptor":
                blob[blob.index(b"PK\x07\x08") + 4] ^= 1
            archive.write_bytes(blob)
            out = root / archive.name
            url = f"http://127.0.0.1:{server.server_port}/{archive.name}"
            job = json.loads(cli("get", url, "--allow-private", "--output", out,
                                 expected=2 if blocked else 0))[0]
            assert job["phase"] == ("quarantined" if blocked else "complete"), job
            if blocked:
                assert not out.exists()
                out = store / "quarantine" / (job["id"] + ".blocked")
            assert out.read_bytes() == archive.read_bytes()
            if not blocked:
                report = job["archive_inspection"]
                assert report["zip_entries"] == count and report["sampled_entries"] == min(count, 128), report
                assert report["limited"] == (count > 128), report
            if name == "limited":
                assert "未能完整检查" in job["detail"], job
                again = json.loads(cli("get", url, "--allow-private", "--output", out))[0]
                assert again["archive_inspection"] == report
                held = root / "limited-pending.zip"
                again = json.loads(cli("get", url, "--allow-private", "--safety", "enhanced", "--output", held,
                                       expected=2))[0]
                assert again["phase"] == "awaiting-scan" and again["archive_inspection"] == report
                assert not held.exists()
    finally:
        server.shutdown()
        server.server_close()
        thread.join()
    print("PASS archive delivery, quarantine and limited inspection disclosure")


def check_managed_preview(store, good, probe, send):
    # Only use temporary copies of the pinned release on Windows.
    target = store / "components" / "ffmpeg-9.1-win-x64" / "ffprobe.exe"
    target.parent.mkdir(parents=True)
    digest = hashlib.sha256(good.read_bytes()).hexdigest()
    asset = dict(title=good.name, kind="audio", url=good.as_uri(), sha256=digest)
    with target.open("wb") as blob:
        blob.truncate(110_374_912)  # same size as the pinned file, inert contents
    reply = send("preview", asset=asset, start=0)
    assert "完整性检查失败" in reply.get("error", ""), reply
    shutil.copyfile(probe, target)
    wrong = dict(asset, sha256="0" * 64)
    assert "SHA-256" in send("preview", asset=wrong, start=0)["error"]
    for _ in range(2):
        reply = send("preview", asset=asset, start=0)
        assert 0.09 < reply["value"]["duration"] < 0.11, reply
        send("release_preview")
    try:
        with target.open("r+b"):
            raise AssertionError("An active verified tool remained writable")
    except PermissionError:
        pass
    (target.parent / "unexpected.dll").write_bytes(b"unexpected test data")
    assert "完整性检查失败" in send("preview", asset=asset, start=0)["error"]
    print("PASS managed FFprobe, same-size corruption, original digest, preview SHA-256 and extra member")


def check_desktop(exe, store, job, good, probe, checks):
    """Exercise the private pipe without starting a GUI or a shell file handler."""
    with subprocess.Popen([exe, "--data-dir", store, "desktop-session"], text=True, encoding="utf-8",
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE) as app:
        timer = threading.Timer(45 + checks, app.kill)
        timer.start()
        try:
            def send(op, **fields):
                app.stdin.write(json.dumps({"op": op, "id": 7, **fields}) + "\n")
                app.stdin.flush()
                for line in app.stdout:
                    msg = json.loads(line)
                    if msg.get("id") == 7:
                        return msg
                raise RuntimeError(f"No response to {op}")

            initial = send("init")["value"]
            item = next(row for row in initial["jobs"] if row["id"] == job["id"])
            assert item["phase"] == "complete" and Path(item["path"]).samefile(good)
            assert all(isinstance(initial["scannerSupport"][s], bool) for s in ("defender", "eset"))
            if probe:
                check_managed_preview(store, good, probe, send)
            if checks:
                from benchmark_inspection import check_session

                def verify():
                    result = send("verify-open", task=job["id"])
                    assert result.get("value") == item["path"], result
                check_session(app, verify, checks)
            assert send("verify-open", task=job["id"])["value"] == item["path"]
            content = good.read_bytes()
            good.write_bytes(content[:-1] + b"\x01")
            assert "文件已变化" in send("verify-open", task=job["id"])["error"]
            assert good.read_bytes() == content[:-1] + b"\x01"
            good.write_bytes(content)
            send("settings", security="enhanced")
            assert "error" in send("verify-open", task=job["id"])
            send("settings", security="standard")
            assert send("verify-open", task=job["id"])["value"] == item["path"]
            send("remove-job", task=job["id"])
            assert "error" in send("verify-open", task=job["id"])
            assert good.read_bytes() == content
        finally:
            app.stdin.close()
            try:
                assert app.wait(timeout=8) == 0
            except subprocess.TimeoutExpired:
                app.kill()
                raise
            finally:
                timer.cancel()
    print("PASS desktop pre-open, same-size edit, changed policy and removal without opening a viewer")


def check_worker(exe, store, source, root):
    worker = exe.with_name("ufd-inspect.exe")
    if os.name != "nt" or not worker.is_file():
        return
    # A bare invocation must not silently accept the isolated entry point.
    with source.open("rb") as sample:
        plain = subprocess.run([worker, "--ufd-inspect-handle", source, "test.wav", "standard"],
                               stdin=sample, capture_output=True, timeout=10)
    assert plain.returncode != 0 and not plain.stdout
    for token in (b"", b"\x00"):
        report = subprocess.run([worker, "--ufd-inspect-child", source, "test.wav", "standard"],
                                input=token, capture_output=True, timeout=10)
        assert report.returncode != 0 and not report.stdout
    # A partial portable upgrade cannot make UFD execute a mismatched helper.
    isolated = root / "fallback"
    isolated.mkdir()
    copy = isolated / exe.name
    shutil.copyfile(exe, copy)
    for label in ("absent", "mismatched"):
        if label == "mismatched":
            (isolated / worker.name).write_bytes(b"inert packaging test")
        config = subprocess.check_output([copy, "--data-dir", store, "security"], timeout=10)
        assert json.loads(config)["worker"] == copy.name
        for extension, status in ((".wav", "complete"), (".pdf.lnk", "quarantined")):
            output = isolated / (label + extension)
            result = subprocess.run([copy, "--data-dir", store, "--quiet", "get", source, "--output", output],
                                    capture_output=True, timeout=30)
            assert result.returncode == (0 if status == "complete" else 2), result
            assert json.loads(result.stdout)[0]["phase"] == status, result
            assert output.exists() == (status == "complete")
    print("PASS unrestricted handle mode refused, startup gate and missing or mismatched helper fallback")


def check_cross_volume(cli, source, scratch):
    if not scratch:
        return
    with tempfile.TemporaryDirectory(dir=scratch) as other:
        assert os.stat(other).st_dev != source.stat().st_dev, "Select a different output volume"
        output = Path(other).resolve() / "copied.wav"
        job = json.loads(cli("get", source, "--output", output))[0]
        assert job["phase"] == "complete" and output.read_bytes() == source.read_bytes()
        if os.name == "nt":
            stream = Path(str(output) + ":Zone.Identifier")
            assert "ZoneId=3" in stream.read_text()
            strict = b"[ZoneTransfer]\r\nZoneId=4\r\nHostUrl=https://example.invalid/test\r\n"
            stream.write_bytes(strict)
            assert json.loads(cli("get", source, "--output", output))[0]["phase"] == "complete"
            assert stream.read_bytes() == strict
            local = source.with_name("restricted.wav")
            local.write_bytes(source.read_bytes())
            Path(str(local) + ":Zone.Identifier").write_bytes(strict)
            copy = output.with_name("restricted-copy.wav")
            assert json.loads(cli("get", local, "--output", copy))[0]["phase"] == "complete"
            assert Path(str(copy) + ":Zone.Identifier").read_bytes() == b"[ZoneTransfer]\r\nZoneId=4\r\n"
            assert copy.read_bytes() == local.read_bytes()
            assert set(Path(other).iterdir()) == {output, copy}
        else:
            assert list(Path(other).iterdir()) == [output]
    print("PASS cross-volume delivery, original bytes, stricter mark and no partial file")


def check_settings(cli):
    with ThreadPoolExecutor(max_workers=2) as pool:
        for _ in range(4):
            cli("settings", "--safety", "standard", "--mode", "lite")
            a = pool.submit(cli, "settings", "--safety", "enhanced")
            b = pool.submit(cli, "settings", "--mode", "balanced")
            a.result()
            b.result()
            saved = json.loads(cli("settings"))
            assert saved["security"] == "enhanced" and saved["performance"] == "balanced", saved
    cli("settings", "--safety", "standard")
    print("PASS four pairs of simultaneous CLI settings updates")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ufd", type=Path, required=True)
    parser.add_argument("--scratch", type=Path, required=True)
    parser.add_argument("--defender", action="store_true", help="Ask installed Microsoft Defender to scan the generated WAV")
    parser.add_argument("--managed-ffprobe", type=Path, help="Windows x64 pinned FFprobe for real preview checks")
    parser.add_argument("--cross-volume", type=Path, help="Existing scratch parent on another local volume")
    parser.add_argument("--session-checks", type=int, default=0, help="Repeat open checks on one live Windows core")
    args = parser.parse_args()
    if not 0 <= args.session_checks <= 512 or (args.session_checks and os.name != "nt"):
        parser.error("--session-checks requires Windows and at most 512 checks")
    exe = args.ufd.resolve(strict=True)
    args.scratch.mkdir(exist_ok=True, parents=True)
    with tempfile.TemporaryDirectory(dir=args.scratch) as tmp:
        root = Path(tmp).resolve()
        store = root / "UFD Files"

        def cli(*argv, expected=0):
            run = subprocess.run([str(exe), "--quiet", "--data-dir", str(store), *map(str, argv)],
                                 capture_output=True, encoding="utf-8", errors="replace", timeout=220)
            if run.returncode != expected:
                raise RuntimeError((argv, run.returncode, run.stderr, run.stdout))
            return run.stdout

        check_usage_policy(exe, store, cli)
        status = json.loads(cli("security"))
        assert status["engine"] == "HyperShield-EXLite v2.0 Reinforced"
        assert status["limits"]["appcontainer_required"] == (os.name == "nt")
        assert status["limits"]["worker_slots"] == 2 and status["limits"]["deep_scan_slots"] == 1
        assert status["limits"]["external_scan_slots"] == 1
        assert status["limits"]["inline_enhanced_max_bytes"] == status["limits"]["file_prefix_bytes"] == 8192
        assert status["limits"]["zip_sample_limit"] == 128
        assert status["limits"]["worker_commit_bytes"] == (128 * 1024**2 if os.name == "nt" else None)
        if os.name == "nt" and (exe.parent / "SHA256SUMS").is_file():
            assert status["worker"] == "ufd-inspect.exe", status
        else:
            assert status["worker"] in (exe.name, "ufd-inspect.exe"), status
        print("PASS inspection configuration and worker selection")
        check_settings(cli)
        source = root / "lecture.wav"
        with wave.open(str(source), "wb") as track:
            track.setparams((1, 2, 8000, 0, "NONE", "not compressed"))
            track.writeframes(bytes(1600))
        digest = hashlib.sha256(source.read_bytes()).hexdigest()
        if not status["scanner_support"]["eset"]:
            cli("settings", "--eset-scan", "true")
            unavailable = root / "missing-scanner.wav"
            held = json.loads(cli("get", source, "--output", unavailable, expected=2))[0]
            assert held["phase"] == "awaiting-scan" and "ESET" in held["detail"], held
            assert not unavailable.exists()
            cli("settings", "--eset-scan", "false")
            held = json.loads(cli("resume", held["id"], expected=2))
            assert held["phase"] == "awaiting-scan" and "已关闭" in held["detail"]
            assert not unavailable.exists()
            print("PASS unavailable ESET holds a standard download across settings changes")
        pending = root / "held.wav"
        job = json.loads(cli("get", source, "--safety", "enhanced", "--output", pending, expected=2))[0]
        assert job["phase"] == "awaiting-scan" and not pending.exists()
        # A fresh process still remembers the strongest requested policy.
        retry = json.loads(cli("get", source, "--safety", "standard", "--output", pending, expected=2))[0]
        assert retry["id"] == job["id"] and retry["phase"] == "awaiting-scan" and not pending.exists()
        disguised = root / "lecture.pdf.lnk"
        blocked = json.loads(cli("get", source, "--output", disguised, expected=2))[0]
        item = store / "quarantine" / (blocked["id"] + ".blocked")
        assert blocked["phase"] == "quarantined" and not disguised.exists()
        assert hashlib.sha256(item.read_bytes()).hexdigest() == digest
        if os.name == "nt":
            assert "ZoneId=3" in Path(str(item) + ":Zone.Identifier").read_text()
        good = root / "published.wav"
        ready = json.loads(cli("get", source, "--output", good))[0]
        assert ready["phase"] == "complete" and hashlib.sha256(good.read_bytes()).hexdigest() == digest
        cli("get", source, "--safety", "enhanced", "--output", good, expected=1)
        assert hashlib.sha256(good.read_bytes()).hexdigest() == digest
        print("PASS pending across restart, immutable release level, quarantine bytes and origin mark", flush=True)
        check_desktop(exe, store, ready, good, args.managed_ffprobe, args.session_checks)
        check_worker(exe, store, source, root)
        check_cross_volume(cli, source, args.cross_volume)
        check_content_delivery(root, store, cli)
        check_archive_delivery(root, store, cli)
        for mode, phase in [("standard", "complete"), ("enhanced", "awaiting-scan")]:
            batch = [root / f"{mode}-{i}.wav" for i in range(24)]
            for path in batch:
                path.write_bytes(source.read_bytes())
            results = json.loads(cli("get", *batch, "--safety", mode,
                                     expected=0 if mode == "standard" else 2))
            assert len(results) == len(batch) and all(j["phase"] == phase for j in results), results
            for path in batch:
                delivered = store / "Downloads" / path.name
                if mode == "standard":
                    assert hashlib.sha256(delivered.read_bytes()).hexdigest() == digest
                else:
                    assert not delivered.exists()
            print("PASS", mode, len(batch), phase)
        if args.defender:
            cli("settings", "--defender-scan", "true")
            result = subprocess.run([str(exe), "--quiet", "--data-dir", str(store), "resume", job["id"]],
                                    capture_output=True, encoding="utf-8", errors="replace", timeout=220)
            if result.returncode not in (0, 2):
                raise RuntimeError((result.returncode, result.stderr, result.stdout))
            report = json.loads(result.stdout)
            assert "Microsoft Defender" in report["detail"], report
            support = status["scanner_support"]
            if support["defender"] and support["defender_running"] is False:
                assert report["phase"] == "awaiting-scan" and "服务未运行" in report["detail"], report
            if report["phase"] == "complete":
                assert pending.is_file() and hashlib.sha256(pending.read_bytes()).hexdigest() == digest
            else:
                assert report["phase"] == "awaiting-scan" and not pending.exists(), report
            print("Defender:", report["phase"], report["detail"], flush=True)
            if report["phase"] == "awaiting-scan":
                cli("settings", "--defender-scan", "false")
                again = json.loads(cli("resume", job["id"], expected=2))
                assert again["phase"] == "awaiting-scan" and not pending.exists()
                assert "已关闭" in again["detail"], again


if __name__ == "__main__":
    main()
