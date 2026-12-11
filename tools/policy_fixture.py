"""Read the usage policy version of the executable exercised by a test."""


def policy_version(policy_text):
    _, marker, version = policy_text.splitlines()[0].rpartition(" v")
    if not marker or not version.isdecimal():
        raise ValueError("Missing UFD usage policy version")
    return version
