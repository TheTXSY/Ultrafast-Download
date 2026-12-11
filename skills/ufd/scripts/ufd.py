"""Run the installed UFD CLI or fetch one exact public GitHub Release asset."""

import argparse
import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys
from urllib.parse import urlsplit


SKILL = Path(__file__).resolve().parents[1]
VERSION = re.compile(r"ufd \d+\.\d+\.\d+(?:[-+][a-zA-Z0-9.+-]+)?\s*")
PACKAGE = re.compile(r"UFD-(\d+)\.(\d+)\.(\d+)-(.+)")
SHA256 = re.compile(r"[a-fA-F0-9]{64}")


def installation_settings():
    settings = SKILL / "installation.json"
    if settings.is_file():
        return json.loads(settings.read_text(encoding="utf-8"))
    return {}


def project_root(settings):
    if root := settings.get("ufd_root"):
        return Path(root).resolve()
    checkout = SKILL.parent.parent
    if (checkout / "Cargo.toml").is_file() and (checkout / "src" / "bin" / "ufd.rs").is_file():
        return checkout
    return None


def packaged_cores(root):
    architecture = {"amd64": "x86_64", "arm64": "aarch64"}.get(
        platform.machine().lower(), platform.machine().lower()
    )
    target_marker = {"Windows": "-windows-msvc", "Linux": "-linux-", "Darwin": "-apple-darwin"}.get(
        platform.system()
    )
    if not target_marker:
        return []
    filename = "ufd-cli.exe" if os.name == "nt" else "ufd-cli"
    found = []
    for parent in [root, root / "dist"]:
        for folder in parent.glob("UFD-*"):
            match = PACKAGE.fullmatch(folder.name)
            if not match:
                continue
            target = match[4]
            core = folder / filename
            if target.startswith(architecture + "-") and target_marker in target and core.is_file():
                found.append((tuple(int(n) for n in match.groups()[:3]), core))
    return [core for _, core in sorted(found, key=lambda entry: entry[0], reverse=True)]


def core_version(core):
    try:
        version = subprocess.run([str(core), "--version"], capture_output=True, text=True,
                                 encoding="utf-8", timeout=8, check=False)
        if version.returncode == 0 and VERSION.fullmatch(version.stdout):
            return version.stdout.strip()
    except (OSError, subprocess.TimeoutExpired, UnicodeError):
        pass
    return None


def locate_core(override, root):
    if override:
        core = Path(override).expanduser().resolve()
        version = core_version(core) if core.is_file() else None
        if not version:
            raise ValueError("The selected executable is not a working UFD CLI.")
        return core, version
    candidates = packaged_cores(root) if root else []
    if root:
        candidates.append(root / "target" / "release" / ("ufd.exe" if os.name == "nt" else "ufd"))
    for name in ("ufd-cli", "ufd"):
        if executable := shutil.which(name):
            candidates.append(Path(executable).resolve())
    for core in candidates:
        if core.is_file() and (version := core_version(core)):
            return core, version
    raise ValueError("UFD CLI was not found. Extract a UFD release ZIP and point UFD_CLI at its CLI, or install ufd on PATH.")


def release_get(base, args, parser):
    source = urlsplit(args.release)
    path = source.path.rstrip("/").split("/")
    if (source.scheme != "https" or source.netloc.lower() != "github.com"
            or len(path) < 4 or path[3] != "releases"
            or (path[4:] not in ([], ["latest"]) and not (len(path) == 6 and path[4] == "tag" and path[5]))
            or not path[1] or not path[2] or source.query or source.fragment):
        parser.error("use a github.com release page, /releases/latest, or /releases/tag/TAG")
    if args.sha256 and not SHA256.fullmatch(args.sha256):
        parser.error("--sha256 must be a 64-digit hexadecimal digest")
    result = subprocess.run([*base, "--quiet", "resolve", args.release],
                            stdout=subprocess.PIPE, encoding="utf-8", check=False)
    if result.returncode:
        return result.returncode
    assets = json.loads(result.stdout)["assets"]
    matches = [asset for asset in assets if asset.get("title") == args.asset]
    if len(matches) != 1:
        raise ValueError("The selected release must have exactly one asset with that filename.")
    selected = matches[0]
    published = selected.get("sha256")
    if published and not SHA256.fullmatch(published):
        raise ValueError("UFD returned an invalid publisher digest.")
    if published and args.sha256 and published.lower() != args.sha256.lower():
        raise ValueError("The supplied checksum disagrees with the release digest.")
    command = [*base, "--quiet", "get", selected["url"], "--mode", args.mode,
               "--output", str(args.output.resolve())]
    if checksum := args.sha256 or published:
        command.extend(["--sha256", checksum])
    return subprocess.run(command, check=False).returncode


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ufd-cli", help="trusted UFD executable, overriding UFD_CLI")
    parser.add_argument("--data-dir", type=Path, help="explicit UFD state directory")
    parser.add_argument("command", choices=("status", "native", "release-get"))
    parser.add_argument("arguments", nargs=argparse.REMAINDER)
    prefix = parser.parse_args()
    if prefix.command == "release-get":
        release = argparse.ArgumentParser(prog=f"{parser.prog} release-get")
        release.add_argument("release")
        release.add_argument("asset")
        release.add_argument("--output", type=Path, required=True)
        release.add_argument("--sha256")
        release.add_argument("--mode", choices=("lite", "balanced", "ultra-fast"), default="ultra-fast")
        args = release.parse_args(prefix.arguments)
    elif prefix.command == "status" and prefix.arguments:
        parser.error("status does not take additional arguments")

    settings = installation_settings()
    override = prefix.ufd_cli or os.environ.get("UFD_CLI") or settings.get("ufd_cli")
    core, version = locate_core(override, None if override else project_root(settings))
    data = (prefix.data_dir or Path.cwd() / "UFD Files").expanduser().resolve()
    if prefix.command == "status":
        print(json.dumps({"cli": str(core), "version": version, "data_dir": str(data)}, ensure_ascii=True))
        return 0
    base = [str(core), "--data-dir", str(data)]
    if prefix.command == "native":
        return subprocess.run([*base, *(prefix.arguments or ["--help"])], check=False).returncode
    return release_get(base, args, release)


if __name__ == "__main__":
    try:
        sys.exit(main())
    except KeyboardInterrupt:
        sys.exit(130)
    except (OSError, ValueError, KeyError) as error:
        print(f"UFD skill: {error}", file=sys.stderr)
        sys.exit(1)
