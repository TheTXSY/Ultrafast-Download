"""Compare Windows UFD workers or two complete local CLI batches. No remote downloads."""
import argparse
import ctypes as c
import hashlib
import json
import statistics
import subprocess
import tempfile
import time
import wave
import zipfile
from pathlib import Path


class Memory(c.Structure):
    _fields_ = [("cb", c.c_uint32), ("faults", c.c_uint32),
                ("peak", c.c_size_t), ("rest", c.c_size_t * 7)]


class Accounting(c.Structure):
    _fields_ = [("user", c.c_int64), ("kernel", c.c_int64), ("period", c.c_int64 * 2),
                ("faults", c.c_uint32), ("created", c.c_uint32),
                ("active", c.c_uint32), ("terminated", c.c_uint32)]


class BasicLimits(c.Structure):
    _fields_ = [("times", c.c_int64 * 2), ("flags", c.c_uint32),
                ("working_set", c.c_size_t * 2), ("active", c.c_uint32),
                ("affinity", c.c_size_t), ("priority", c.c_uint32), ("scheduling", c.c_uint32)]


class ExtendedLimits(c.Structure):
    _fields_ = [("basic", BasicLimits), ("io", c.c_uint64 * 6),
                ("limits", c.c_size_t * 2), ("process_peak", c.c_size_t), ("job_peak", c.c_size_t)]


class ProcessIds(c.Structure):
    _fields_ = [("assigned", c.c_uint32), ("count", c.c_uint32), ("pid", c.c_size_t * 64)]


def file_digest(path):
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(128 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def read_bytes(handle):
    io = (c.c_uint64 * 6)()
    if not c.windll.kernel32.GetProcessIoCounters(handle, c.byref(io)):
        raise c.WinError()
    return io[3]


def process_name(kernel, pid):
    """Resolve one PID from our private measurement job only."""
    kernel.OpenProcess.restype = c.c_void_p
    process = c.c_void_p(kernel.OpenProcess(0x1000, 0, pid))
    if not process.value:
        return None
    try:
        buffer = c.create_unicode_buffer(1024)
        size = c.c_uint32(len(buffer))
        if kernel.QueryFullProcessImageNameW(process, 0, buffer, c.byref(size)):
            return Path(buffer.value).name.lower()
    finally:
        kernel.CloseHandle(process)


def check_session(app, verify, count):
    """Measure a live Windows desktop core after repeated open checks."""
    kernel = c.windll.kernel32
    kernel.CreateJobObjectW.restype = c.c_void_p
    process = c.c_void_p(int(app._handle))
    job = c.c_void_p(kernel.CreateJobObjectW(None, None))
    if not job.value:
        raise c.WinError()

    def idle():
        info = Accounting()
        for _ in range(200):
            if not kernel.QueryInformationJobObject(job, 1, c.byref(info), c.sizeof(info), None):
                raise c.WinError()
            if info.active == 1:
                break
            time.sleep(.005)
        if info.active != 1 or app.poll() is not None:
            raise RuntimeError("Expected only the original desktop core to remain")
        handles = c.c_uint32()
        memory = Memory()
        memory.cb = c.sizeof(memory)
        if not kernel.GetProcessHandleCount(process, c.byref(handles)):
            raise c.WinError()
        if not c.windll.psapi.GetProcessMemoryInfo(process, c.byref(memory), memory.cb):
            raise c.WinError()
        return dict(created=info.created, active=info.active, handles=handles.value,
                    working_set_mib=round(memory.rest[0] / 1048576, 3))

    try:
        if not kernel.AssignProcessToJobObject(job, process):
            raise c.WinError()
        for _ in range(4):
            verify()
        before = idle()
        for _ in range(count):
            verify()
        after = idle()
        if after["created"] - before["created"] < count:
            raise RuntimeError("Expected an independent worker for each verification")
        print("PASS desktop session", count, "checks, before", before, "after", after)
    finally:
        kernel.CloseHandle(job)


def batch(exe, paths, mode, digest, trace):
    """An outer accounting job measures only this CLI and its descendants."""
    kernel = c.windll.kernel32
    kernel.CreateJobObjectW.restype = c.c_void_p
    with tempfile.TemporaryDirectory(dir=paths[0].parent) as folder:
        store = Path(folder) / "data"
        cli = [exe, "--data-dir", store, "--quiet"]
        subprocess.run([*cli, "policy", "accept", "--version", "1"], check=True,
                       capture_output=True, timeout=20)
        job = c.c_void_p(kernel.CreateJobObjectW(None, None))
        if not job.value:
            raise c.WinError()

        def query(kind, result):
            if not kernel.QueryInformationJobObject(job, kind, c.byref(result), c.sizeof(result), None):
                raise c.WinError()
            return result

        try:
            peak = 0
            names = {}
            workers = {exe.name.lower(), "ufd-inspect.exe"}
            with tempfile.TemporaryFile(dir=folder) as output:
                start = time.perf_counter()
                with subprocess.Popen([*cli, "get", *paths, "--safety", mode], stdout=output) as proc:
                    if not kernel.AssignProcessToJobObject(job, c.c_void_p(int(proc._handle))):
                        proc.kill()
                        raise c.WinError()
                    while proc.poll() is None:
                        ids = query(3, ProcessIds())
                        active = 0
                        for pid in ids.pid[:ids.count]:
                            if pid == proc.pid:
                                continue
                            if pid not in names:
                                names[pid] = process_name(kernel, pid)
                            active += names[pid] in workers
                        peak = max(peak, active)
                        if time.perf_counter() - start > 150:
                            proc.kill()
                            raise TimeoutError(exe)
                        time.sleep(.003)
                    elapsed = time.perf_counter() - start
                    cli_reads = read_bytes(c.c_void_p(int(proc._handle)))
                    for _ in range(100):
                        stats = query(1, Accounting())
                        if not stats.active:
                            break
                        time.sleep(.005)
                    limits = query(9, ExtendedLimits())
                    output.seek(0)
                    records = json.load(output)
                    expected = "complete" if mode == "standard" else "awaiting-scan"
                    if proc.returncode != (0 if mode == "standard" else 2) or len(records) != len(paths):
                        raise RuntimeError((proc.returncode, records))
                    for item in records:
                        if item["phase"] != expected or item["sha256"] != digest:
                            raise RuntimeError(item)
                    for sample in paths:
                        out = store / "Downloads" / sample.name
                        if mode == "standard":
                            if file_digest(out) != digest:
                                raise RuntimeError(out)
                        elif out.exists():
                            raise RuntimeError(out)
                    if stats.created < 1 + len(paths) or stats.active or not peak:
                        raise RuntimeError(f"Unexpected process accounting: {stats.created} created, {stats.active} active")
                    if trace:
                        print(exe.name, mode, "processes created", stats.created,
                              "sampled children", {str(n): list(names.values()).count(n) for n in set(names.values())})
                    return (elapsed * 1000, (stats.user + stats.kernel) / 10000,
                            limits.job_peak / 1048576, peak, cli_reads / 1048576)
        finally:
            kernel.CloseHandle(job)


def inspect(exe, sample, mode, entries):
    start = time.perf_counter()
    with subprocess.Popen([exe, "--ufd-inspect-file", sample, sample.name, mode],
                          stdout=subprocess.PIPE) as proc:
        spawned = time.perf_counter()
        try:
            output, _ = proc.communicate(timeout=25)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()
            raise
        end = time.perf_counter()
        if proc.returncode:
            raise RuntimeError(output)
        report = json.loads(output)
        if report["issues"]:
            raise RuntimeError(report)
        if entries and "archive" in report:
            archive = report["archive"]
            if (archive["zip_entries"] != entries or archive["sampled_entries"] != min(128, entries)
                    or archive["limited"] != (entries > 128)):
                raise RuntimeError(report)
        handle = c.c_void_p(int(proc._handle))
        mem = Memory()
        mem.cb = c.sizeof(mem)
        if not c.windll.psapi.GetProcessMemoryInfo(handle, c.byref(mem), mem.cb):
            raise c.WinError()
        return ((end - start) * 1000, (spawned - start) * 1000,
                (end - spawned) * 1000, mem.peak / 1048576, read_bytes(handle))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("before", type=Path)
    parser.add_argument("after", type=Path)
    workload = parser.add_mutually_exclusive_group()
    workload.add_argument("--batch", type=int, default=0, help="Compare CLI batches of this many 1.6 KiB WAVs")
    parser.add_argument("--sample-bytes", type=int, help="Total bytes in each batch WAV, including its 44-byte header")
    workload.add_argument("--zip-entries", type=int, default=0, help="Compare workers on a ZIP of small text files")
    workload.add_argument("--import-mib", type=int, default=0, help="Compare checked CLI imports of one silent WAV")
    workload.add_argument("--binary-bytes", type=int, default=64 * 1048576,
                          help="Direct worker input length in bytes (default 64 MiB)")
    parser.add_argument("--runs", type=int, default=10, help="Timed runs per variant, after one warmup")
    parser.add_argument("--scratch", type=Path, help="Existing temporary parent directory")
    parser.add_argument("--trace", action="store_true", help="Show sampled child names in each CLI run")
    args = parser.parse_args()
    if args.runs < 1 or not 0 <= args.batch <= 128 or not 0 <= args.zip_entries <= 8192 or not 0 <= args.import_mib <= 1024:
        parser.error("Choose at least one run, up to 128 batch inputs, 8192 ZIP entries or a 1024 MiB import.")
    if args.sample_bytes is not None and (not args.batch or not 46 <= args.sample_bytes <= 1048576 or args.sample_bytes % 2):
        parser.error("--sample-bytes needs --batch and an even WAV size between 46 and 1048576.")
    if not 0 <= args.binary_bytes <= 1024 * 1048576:
        parser.error("--binary-bytes requires a file between 0 and 1 GiB.")
    with tempfile.TemporaryDirectory(dir=args.scratch) as tmp:
        path = Path(tmp) / "lecture.bin"
        measure_cli = args.batch or args.import_mib
        if measure_cli:
            samples = [path.with_name(f"sample-{n}.wav") for n in range(args.batch or 1)]
            for sample in samples:
                with wave.open(str(sample), "wb") as track:
                    track.setparams((1, 2, 8000, 0, "NONE", "not compressed"))
                    if args.import_mib:
                        block = bytes(1048576)
                        for _ in range(args.import_mib):
                            track.writeframesraw(block)
                    else:
                        track.writeframes(bytes((args.sample_bytes or 1644) - 44))
                expected_size = args.import_mib * 1048576 + 44 if args.import_mib else (args.sample_bytes or 1644)
                if sample.stat().st_size != expected_size:
                    raise RuntimeError("Unexpected WAV length")
            digest = file_digest(samples[0])
            columns = "total ms, tree CPU ms, peak job commit MiB, sampled peak workers, CLI read MiB"
        else:
            if args.zip_entries:
                path = path.with_suffix(".zip")
                with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as archive:
                    for i in range(args.zip_entries):
                        archive.writestr(f"notes/{i}.txt", b"lesson notes")
            else:
                with path.open("wb") as output:
                    output.truncate(args.binary_bytes)
            columns = "total ms, spawn ms, after spawn ms, peak working set MiB, read bytes"
        for mode in ("standard", "enhanced"):
            runs = {path.resolve(): [] for path in (args.before, args.after)}
            for i in range(1 + args.runs):
                for exe in (list(runs) if i % 2 else reversed(runs)):
                    row = (batch(exe, samples, mode, digest, args.trace) if measure_cli
                           else inspect(exe, path, mode, args.zip_entries))
                    if i:
                        runs[exe].append(row)
            for exe, rows in runs.items():
                print(mode, exe, f"medians ({len(rows)} runs) {columns}:",
                      *(round(statistics.median(series), 3) for series in zip(*rows)), flush=True)
                print("maxima:", *(round(max(series), 3) for series in zip(*rows)), flush=True)
