"""Usage policy setup for disposable benchmark stores, including older baselines."""
import subprocess


def accept_fixture_policy(command, *, env=None):
    if "--data-dir" not in command:
        raise ValueError("A test data directory is required")
    header = subprocess.check_output([*command, "policy", "show"], env=env,
                                     encoding="utf-8", timeout=20).splitlines()[0]
    version = header.rsplit(" v", 1)[-1]
    if version not in ("1", "3", "4"):
        raise ValueError(f"Unrecognized test policy header: {header}")
    subprocess.run([*command, "policy", "accept", "--version", version], env=env,
                   check=True, capture_output=True, timeout=20)
