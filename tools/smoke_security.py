"""Exercise security decisions through the packaged CLI using harmless local media."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
from policy_fixture import policy_version
import tempfile
import wave


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ufd", type=Path, required=True)
    parser.add_argument("--scratch", type=Path, required=True)
    parser.add_argument("--defender", action="store_true", help="Ask installed Microsoft Defender to scan the generated WAV")
    args = parser.parse_args()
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

        cli("policy", "accept", "--version", policy_version(cli("policy", "show")))
        source = root / "lecture.wav"
        with wave.open(str(source), "wb") as track:
            track.setparams((1, 2, 8000, 0, "NONE", "not compressed"))
            track.writeframes(bytes(1600))
        digest = hashlib.sha256(source.read_bytes()).hexdigest()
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
        if args.defender:
            cli("settings", "--defender-scan", "true")
            result = subprocess.run([str(exe), "--quiet", "--data-dir", str(store), "resume", job["id"]],
                                    capture_output=True, encoding="utf-8", errors="replace", timeout=220)
            if result.returncode not in (0, 2):
                raise RuntimeError((result.returncode, result.stderr, result.stdout))
            report = json.loads(result.stdout)
            assert "Microsoft Defender" in report["detail"], report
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
