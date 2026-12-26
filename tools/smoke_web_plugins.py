"""Exercise the packaged desktop protocol with a throwaway profile and the public signed catalog."""
import json
import subprocess
import sys
import tempfile
from pathlib import Path
from fixture_policy import accept_fixture_policy


def main():
    with tempfile.TemporaryDirectory(prefix="ufd-market-") as root:
        cli = [sys.argv[1], "--data-dir", root]
        accept_fixture_policy(cli)
        with subprocess.Popen([*cli, "desktop-session"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                              encoding="utf-8") as proc:
            def call(action, plugin="adblock", revision=None, expected_error=None):
                proc.stdin.write(json.dumps(dict(op="web-plugins", action=action, plugin=plugin, revision=revision, id=1)) + "\n")
                proc.stdin.flush()
                for line in proc.stdout:
                    value = json.loads(line)
                    if value.get("id") == 1:
                        if expected_error:
                            assert expected_error in value.get("error", ""), value
                            return
                        assert "error" not in value, value
                        return value["value"]
                raise RuntimeError("desktop session exited")

            try:
                assert call("list")["source"] == "bundled"
                data = call("refresh")
                print("Source", data["source"], "revision", data["revision"], flush=True)
                assert data["source"] == "github"
                assert call("list")["source"] == "cache"
                for item in data["entries"]:
                    name = item["manifest"]["id"]
                    if not item["compatible"] or item["manifest"]["permission"] != "web.filter-host":
                        continue
                    call("install", name, data["revision"] + 1, "catalog changed")
                    assert not call("rules")["filters"]
                    call("install", name, data["revision"])
                    assert call("rules")["filters"][0]["id"] == name
                    call("disable", name)
                    assert not call("rules")["filters"]
                    call("enable", name)
                    assert call("rules")["filters"]
                    path = Path(root) / "web-plugins" / f"pack-{name}.json"
                    saved = json.loads(path.read_bytes())
                    saved["current"]["payload"] += " "
                    path.write_text(json.dumps(saved), "utf-8")
                    assert not call("rules")["filters"]
                    assert any(e["damaged"] for e in call("list")["entries"])
                    call("remove", name)
                    assert not path.exists()
                    print("PASS", name, "download, activation, tamper rejection, removal")
                assert not list((Path(root) / "Downloads").glob("*"))
            finally:
                proc.stdin.close()
                proc.wait(timeout=10)


if __name__ == "__main__":
    main()
