# Beyond Safety · UFD 0.5.0

HyperShield-EXLite v2.0 Reinforced runs on demand. The Windows package adds a 465.5 KiB worker that exits after each file. UFD installs no service or virtual machine. Run `ufd-cli.exe security` to see the selected worker, scanner availability, policy and inspection limits without starting a scan.

## What gets released

| Condition | Standard | Enhanced |
| --- | --- | --- |
| Basic checks pass, no scanner selected, no reported limitations | Deliver | Hold |
| At least one scanner selected, all checks pass, no reported limitations | Deliver | Deliver |
| Partial archive inspection with otherwise successful required checks | Deliver with a limitation notice | Hold |
| Required scanner unavailable, stopped, timed out or inconclusive | Hold | Hold |
| Inspection fails or yields an invalid report | Withhold | Withhold |
| Confirmed detection, deceptive executable, unsafe ZIP structure or trusted checksum mismatch on a new download | Quarantine | Quarantine |

New requests can raise the configured security level. A task retains its stronger requirements across restarts. Disabling a scanner never clears an earlier requirement for that scanner. A failed check on a previously published file blocks reuse or opening in UFD and leaves that file in place. Archive counts describe header samples, never a guarantee that all members are safe.

## Boundaries

### Worker lifecycle

The packaged Windows CLI hashes the inspector against a digest embedded at build time and keeps a read-only handle. Missing or altered workers are skipped. The CLI then runs its own inspection entry point in a separate child. Both paths use the same [Windows AppContainer](https://learn.microsoft.com/en-us/windows/win32/secauthz/implementing-an-appcontainer). The core creates a randomly named Windows profile on the first inspection, shares it within that engine and requests deletion after its last use. An abrupt process termination or an OS cleanup failure can leave a profile behind. UFD does not reuse a profile from an earlier engine.

The parent supplies [process attributes](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-updateprocthreadattribute) at creation. The allowlist contains the pinned input handle and a report pipe. The parent verifies AppContainer membership and an empty capability set before resuming the suspended thread. The inspector checks its token again and reads the inherited handle. Neither the input directory nor the package directory gets a new access rule. Failure to establish isolation blocks delivery.

The parent applies [Windows Job Object limits](https://learn.microsoft.com/en-us/windows/win32/procthread/job-objects) at creation. Each job allows one process, caps committed memory at 128 MiB and terminates its worker when the job closes. The cap reserves no memory. The parent allows 20 seconds for the inspection exchange and at most 8 KiB of report data. An unresponsive child is stopped. Direct SDK users must set an inspection worker for out-of-process execution.

### Concurrency

Up to two inspections per core process. If the entire file fits in the initial 8 KiB, an enhanced local check reuses that buffer. Larger enhanced checks and all external scanner requests share one additional serial slot. Each external command has a separate 180-second timeout. Independent CLI processes have independent limits. These bounds do not cover downloads, third-party antivirus services, browser engines or media decoders.

### File identity

On Windows the same [write- and replacement-denying handle](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-createfilew) spans the SHA-256 check, inspection and publication. Only that live handle can reuse its digest. A fresh handle always rehashes. Cross-volume publication recomputes the hash while copying to a temporary file, syncs it and commits without overwriting the destination. Unix retains a descriptor, checks identity, length and timestamps, and hashes again before publication. Interrupted jobs revalidate staged bytes. Opening a supported file through the desktop queue rechecks the recorded hash and current policy. Files opened outside UFD are outside this control.

### Origin and tools

On filesystems supporting Windows origin streams, UFD preserves recognized Internet and Restricted Sites marks on recheck. A new copy inherits the restriction level without forwarding a source URL. UFD-managed Windows media tools and their bundled DLLs are checked against a pinned manifest on first use and kept open. User-provided programs and tools on PATH remain separate trust decisions.

### Inspection depth

The worker examines an 8 KiB file prefix. Windows signature checks flag a damaged digest. For enhanced or flagged inputs up to 32 MiB the worker can pass the entire file to the [Windows antimalware interface](https://learn.microsoft.com/en-us/windows/win32/api/amsi/nf-amsi-amsiscanbuffer). Above the 8 KiB prefix it uses a pinned [read-only mapping](https://docs.rs/memmap2/0.9.12/memmap2/struct.MmapOptions.html#method.map_raw_read_only) with no execute permission. A bounded copy is used for in-process SDK checks and when a mapping cannot be created. A [mapped I/O fault](https://learn.microsoft.com/en-us/windows/win32/api/memoryapi/nf-memoryapi-mapviewoffile) that stops a worker leaves no valid report and blocks delivery. Larger files skip this supplementary check. It cannot substitute for a required scanner. UFD interprets ambiguous [Defender](https://learn.microsoft.com/en-us/defender-endpoint/command-line-arguments-microsoft-defender-antivirus) and [ESET](https://help.eset.com/ees/11/en-US/advanced_cmd.html) results conservatively. Antivirus cloud protection follows device settings.

### Archives

The ZIP reader checks up to 8,192 entries, a 16 MiB central directory and 8 GiB declared expansion. It checks local headers, ranges, data descriptors, unsafe paths and target collisions. At most 128 eligible stored or deflated document and media entries are sampled in physical order. Each sample consumes at most 8 KiB of compressed input and 64 bytes of decoded output. The resulting 1 MiB compressed probe budget excludes metadata, integrity hashes and external scanners. Recognized nested archives, encryption, unsupported formats and exhausted sample budgets can limit inspection. UFD never recursively extracts an archive for this check.

### Limits of protection

An AppContainer can still access its own profile and resources Windows makes available to applications. The inspector requests no networking capabilities. System exemptions and host policy can affect the actual restrictions. The parent, third-party scanners, browser, media tools, direct diagnostic entry points and in-process SDK checks are outside this boundary. Antivirus provider and signature service availability can vary under isolation. Linux and macOS launch the CLI as a separate inspection process with an empty inherited environment and the open, read-only file on standard input. They recheck file identity and use a bounded report and timeout. The child retains the current account’s OS permissions. Windows AppContainer and Job Object limits apply only on Windows. Local administrators, a compromised UFD installation and hostile processes acting with the user's privileges are outside this guarantee. Header inspection and local hashes alone cannot establish publisher identity or absence of malware.

## Windows x64 AppContainer results

The Windows x64 release archive is 53,131,901 bytes. SHA-256 `a73ac80a40c64703367c75128a0463f403104f9be4b644c02c2f64f0b4e3c4e4`. In a live desktop core, 256 consecutive rechecks left the handle count at 215. Its working set changed from 16.398 MiB to 16.430 MiB. All inspectors exited.

### Release comparison with 0.4.0

These Windows x64 tests used the packaged CLI and its children. We alternated versions after one warm-up for each mode. Each run used a fresh local data directory. Values are medians. The batch contained 24 WAV files of 1,644 bytes each. The single WAV had 128 MiB of audio data.

| Workload | Runs per version | Time 0.4.0 → 0.5.0 | CPU time 0.4.0 → 0.5.0 | Peak committed memory 0.4.0 → 0.5.0 |
| --- | ---: | ---: | ---: | ---: |
| Batch, standard | 6 | 674.707 → 506.685 ms | 945.312 → 500.000 ms | 13.492 → 12.184 MiB |
| Batch, enhanced | 6 | 774.922 → 639.436 ms | 1,171.875 → 796.875 ms | 14.355 → 12.281 MiB |
| Single, standard | 4 | 330.461 → 333.850 ms | 312.500 → 234.375 ms | 5.297 → 3.812 MiB |
| Single, enhanced | 4 | 268.663 → 332.953 ms | 257.812 → 226.562 ms | 102.570 → 3.816 MiB |

CPU time and peak committed memory fell in all four workloads. The single file took longer in both modes. Standard mode delivered matching bytes. With no external scanner available, Enhanced ended at Needs review. The measurements exclude the GUI, antivirus services and internet transfers. They describe this machine and do not establish detection rates or resource savings on other systems.

### Earlier local builds before and after isolation

The earlier local Windows 0.5.0 ZIP with isolation is 53,131,866 bytes, up 15,637 bytes from the preceding 0.5.0 build on this machine. The new inspector is 465.5 KiB. The package SHA-256 is `ad0141714f4d26575eaa2a8436e3b334f65b3a2eb85903578f66b56cd6270381`.

The comparison used the two 0.5.0 packages, one warm-up per mode and alternating timed runs. Each run started a fresh CLI with a temporary store. Values are medians. Peak commit covers the CLI process tree and excludes external services. It measures committed memory, which differs from resident memory. The batch contained 24 WAV files of 1,644 bytes each. The single WAV contained a 128 MiB payload. Standard mode delivered matching bytes. Enhanced mode held every file pending a scanner. No external antivirus scan completed in these timings.

| Input and mode | Runs per build | Previous time | Isolated time | Previous peak commit | Isolated peak commit |
| --- | ---: | ---: | ---: | ---: | ---: |
| Batch, standard | 6 | 666.16 ms | 515.05 ms | 11.59 MiB | 11.56 MiB |
| Batch, enhanced | 6 | 739.20 ms | 721.10 ms | 12.73 MiB | 11.85 MiB |
| Single, standard | 4 | 348.13 ms | 377.53 ms | 3.70 MiB | 3.85 MiB |
| Single, enhanced | 4 | 350.14 ms | 377.35 ms | 3.68 MiB | 3.69 MiB |

The isolated version took about 27–29 ms longer on the single input. Each batch shared one profile across its workers and peaked at two sampled inspectors. These measurements include local copying, integrity checks and the release decision. They do not separate the effects of profile setup, process creation, OS caching or provider availability. They make no prediction about network throughput.

### Isolation and recovery

The test process read its designated handle and could not write to it. Windows denied both reads and writes to the adjacent private fixture with error 5. A control connection to a local TCP listener succeeded. The isolated connection timed out and the listener accepted no second connection. The test used no external network endpoint. A cancelled worker released its pinned file before the supervisor returned. A missing executable left the task pending and a retry with an available worker completed. Rust passed 79 tests with all features and 78 without default features. Both configurations passed Clippy with warnings denied.

After four warm-ups, 256 checks in a single live desktop core started 256 new inspectors. Only the core remained. Its handle count stayed at 215 and its working set rose from 16.371 to 16.457 MiB. The earlier build recorded 172 handles and about 13.6 MiB in a separate session. The comparison is indicative and excludes the graphical interface. No UFD inspection profile directory remained after the test.

The packaged CLI passed archive, unavailable scanner, cross-volume delivery, pinned preview tool and worker fallback checks. The offscreen desktop test passed English and French selection, delivery and restart. Defender was stopped and ESET was absent. Detection efficacy with a live provider and execution on other operating systems remain unverified. Both local package copies matched all 29 ZIP entries and their internal checksum manifests.

To repeat the comparison, point `$before` and `$after` to the respective extracted CLI executables and use a writable scratch folder. The two ZIP digests identify the builds. Direct inspector timings skip the supervisor and its isolation setup.

```powershell
python -B tools/benchmark_inspection.py $before $after --batch 24 --runs 6
python -B tools/benchmark_inspection.py $before $after --import-mib 128 --runs 4
python -B tools/smoke_security.py --ufd $after --scratch .ufd-test --session-checks 256
```

## Windows x64 measurements before AppContainer integration

Release builds with Rust 1.98.1. Each comparison included one warm-up per program and mode followed by alternating timed runs on the same machine. All rows report column medians. Inputs were generated locally. A Windows process I/O counter measures logical reads and can omit file-backed paging. Network speed and malware detection rates were outside this experiment.

### A single worker

Time includes startup and receipt of the JSON result. Direct worker calls exclude parent startup, job accounting, full-file hashing, external scanners and publication. Peak working set measures resident memory, including shared pages. The binaries contained zeros. The ZIP contained 8,192 deflated text files. The new worker checked all entry metadata, sampled 128 headers and reported limited coverage.

| Input | Mode | 0.4.0 time | 0.5.0 time | 0.4.0 peak | 0.5.0 peak |
| --- | --- | ---: | ---: | ---: | ---: |
| 64 MiB, 10 runs | Standard | 15.31 ms | 11.39 ms | 14.20 MiB | 5.88 MiB |
| 64 MiB, 10 runs | Enhanced | 47.57 ms | 12.27 ms | 78.54 MiB | 5.88 MiB |
| 32 MiB, 4 runs | Standard | 15.93 ms | 11.72 ms | 14.19 MiB | 5.88 MiB |
| 32 MiB, 4 runs | Enhanced | 175.50 ms | 153.59 ms | 78.57 MiB | 46.39 MiB |
| 32 MiB + 1 byte, 4 runs | Standard | 15.17 ms | 11.66 ms | 14.20 MiB | 5.88 MiB |
| 32 MiB + 1 byte, 4 runs | Enhanced | 47.97 ms | 12.36 ms | 78.56 MiB | 5.87 MiB |
| ZIP, 6 runs | Standard | 40.80 ms | 44.30 ms | 15.29 MiB | 8.28 MiB |
| ZIP, 6 runs | Enhanced | 56.89 ms | 61.37 ms | 23.07 MiB | 17.04 MiB |

The 32 MiB boundary applies only to the supplementary Windows scan. In six additional runs on a 31 MiB WAV the read-only mapping reduced peak process-tree commit from 39.37 to 8.44 MiB compared with a buffered 0.5.0 test build. On a 32 MiB binary the enhanced worker still touched mapped pages, with the same 46.39 MiB median peak working set in both builds. ZIP inspection took 3.50 ms longer in standard mode and 4.47 ms longer in enhanced mode than in 0.4.0.

### CLI process tree

The timer includes a fresh CLI process, local import, SHA-256 verification, inspection and the delivery decision. The harness checked the recorded digest for every job and independently hashed each delivered file outside the timer. Each run used a new data directory. Standard delivered every file. Enhanced retained every file because no external antivirus was selected. A held batch measures time to a pending result.

Process-tree CPU and peak committed memory come from a Windows accounting job covering the CLI and descendants. The peak committed memory is different from the working set above. Worker counts are sampled about every 3 ms and can miss short overlaps. The CLI read counter excludes child I/O.

| Input | Mode | Version | Wall time | Tree CPU | Peak commit | Sampled peak workers | CLI reads |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: |
| 128 MiB WAV | Standard | 0.4.0 | 312.83 ms | 281.25 ms | 5.28 MiB | 1 | 384.00 MiB |
| 128 MiB WAV | Standard | 0.5.0 | 303.68 ms | 195.31 ms | 3.67 MiB | 1 | 256.45 MiB |
| 128 MiB WAV | Enhanced | 0.4.0 | 264.33 ms | 234.38 ms | 102.58 MiB | 1 | 256.00 MiB |
| 128 MiB WAV | Enhanced | 0.5.0 | 294.30 ms | 187.50 ms | 3.67 MiB | 1 | 256.45 MiB |
| 24 small WAVs | Standard | 0.4.0 | 614.70 ms | 765.63 ms | 13.22 MiB | 2 | 0.12 MiB |
| 24 small WAVs | Standard | 0.5.0 | 481.71 ms | 359.38 ms | 11.51 MiB | 2 | 0.53 MiB |
| 24 small WAVs | Enhanced | 0.4.0 | 693.97 ms | 968.75 ms | 14.49 MiB | 2 | 0.08 MiB |
| 24 small WAVs | Enhanced | 0.5.0 | 625.21 ms | 648.44 ms | 13.42 MiB | 2 | 0.53 MiB |

Both workloads used six timed runs. Against 0.4.0, standard batch time fell 21.6% and process-tree CPU time fell 53.1%. The 128 MiB enhanced path consumed less CPU but took 11.3% longer to reach the pending state. The tests do not isolate the cause of that delay. Each small WAV was 1,644 bytes. With no scanner selected, the sampled enhanced worker peak was 2 for 8,192-byte WAVs and 1 for 8,194-byte WAVs in two boundary runs per size. A launch trace of the new 24-file batch showed one CLI, 24 one-shot workers and no extra console hosts.

Two further comparisons used intermediate builds, with six timed runs per variant. In standard mode the new 128 MiB import read 256.45 MiB compared with 384.44 MiB before handle-bound digest reuse and zone propagation. For the 24-file enhanced batch, moving from a serial build to overlapping small local checks changed median wall time from 974.42 to 585.89 ms, with peak process-tree commit changing from 11.68 to 13.10 MiB. These development builds differed in several details, so the timing changes cannot be attributed to a single edit.

### Compared with the previous local 0.5.0 package

Repeating the same 24-file workload against the earlier local ZIP (`5d0d848cef35bf3b02de94de8dd6515771be69d7c20c8159d070a56a1e4c2a5b`) gave these six-run medians. This was a separate comparison from the public 0.4.0 baseline.

| Mode | Previous time | Reinforced time | Previous peak commit | Reinforced peak commit |
| --- | ---: | ---: | ---: | ---: |
| Standard | 683.44 ms | 472.55 ms | 12.76 MiB | 11.70 MiB |
| Enhanced | 1,274.15 ms | 592.46 ms | 11.62 MiB | 12.64 MiB |

In a separate trace the earlier build created 49 processes for the batch. The new build created 25. Both launched a separate inspector for every file. The new workers needed no additional console host. The faster small-file scheduling cost about 1 MiB more peak commit in enhanced mode against the earlier local build.

### Repeated desktop checks

The installed 0.5.0 desktop core verified the same 1,644-byte WAV 512 times after four warm-ups. No player was launched. Windows counted 512 additional worker processes. After the last reply only the original core was active, with 172 handles both before and after. Its working set went from 13.535 to 13.633 MiB. A separate 128-check run also finished at 172 handles with no remaining workers. These are two snapshots of a live Rust core, excluding GUI and third-party antivirus services. They cannot rule out every long-running leak.

## Validation before AppContainer integration

The Windows x64 package was repackaged from the same compiled outputs in a second directory. Both ZIPs were 53,116,229 bytes and had SHA-256 `14a467bcb12796360229d8cf1eb603b35b48be4d162085e4eb4c09d4aa674452`. All 29 archive entries were compared with their extracted copies and the internal checksum list. This verifies repeat packaging on this machine. It does not establish independent clean-build reproducibility or publisher authenticity.

- Rust passed 76 tests with all features and 75 without default features. Both configurations passed Clippy with warnings denied. The standalone debug CLI passed the new delivery smoke test used by the CI workflow.
- Process tests checked the actual Windows job limits, termination on job close, an invalid start signal, oversized output, a missing worker and an altered helper. The mapped-input test checked the bytes, write exclusion and length bounds.
- The packaged CLI handled 13 loopback ZIP fixtures including ZIP64 streaming, inconsistent descriptors, duplicate targets, deceptive names, budget exhaustion, exactly 8,192 entries and an over-limit archive. No live malware samples were used.
- The packaged core verified 24 standard deliveries, withheld 24 enhanced files without a scanner and kept the required policy across retries. Additional checks covered simultaneous settings updates, cross-volume copies with inherited origin restrictions, same-length content changes, verified FFprobe execution and a replaced component.
- Offscreen desktop tests covered Chinese, English and French, limited archive notices, warnings for missing scanners, desktop and browser selections, WebView2, media previews, queue removal and restart. No hardware upscaling benchmark was performed.
- Local transport tests covered FTP, SFTP, HTTP/3, HLS, DASH, BitTorrent v1 and v2, Magnet, media processing, page extraction and offline mirrors. A truncated response was retried. A task interrupted in 0.4.0 resumed in 0.5.0. Eight concurrent CLI processes completed 16 further jobs with 384 MiB of verified output.

Microsoft Defender was installed with its service stopped, and ESET was absent. The packaged tests confirmed that both conditions withheld delivery when that scanner was required. Scanner response classification was also unit-tested. Actual clean and positive vendor scans, live malware detection rates, and macOS and Linux execution remain unverified in this run.

## Reproduce

Use a clean directory with extracted 0.4.0 and 0.5.0 Windows x64 packages. These scripts use temporary stores and generated local inputs. The first smoke command exercises the packaged CLI, the desktop protocol and a loopback HTTP server. Pass `--cross-volume C:\path\to\scratch` for a writable directory on a second local volume, `--managed-ffprobe PATH` for the exact managed FFprobe build, or `--defender` to request a local scan of the generated WAV.

```powershell
$old = 'UFD-0.4.0-x86_64-pc-windows-msvc/ufd-cli.exe'
$new = 'UFD-0.5.0-x86_64-pc-windows-msvc/ufd-cli.exe'
$worker = 'UFD-0.5.0-x86_64-pc-windows-msvc/ufd-inspect.exe'
python -B tools/smoke_security.py --ufd $new --scratch .ufd-test
python -B tools/smoke_security.py --ufd $new --scratch .ufd-test --session-checks 512
python -B tools/benchmark_inspection.py $old $worker --runs 10
python -B tools/benchmark_inspection.py $old $worker --binary-bytes 33554432 --runs 4
python -B tools/benchmark_inspection.py $old $worker --binary-bytes 33554433 --runs 4
python -B tools/benchmark_inspection.py $old $worker --zip-entries 8192 --runs 6
python -B tools/benchmark_inspection.py $old $new --import-mib 128 --runs 6
python -B tools/benchmark_inspection.py $old $new --batch 24 --runs 6 --trace
python -B tools/benchmark_inspection.py $old $new --import-mib 31 --runs 2
python -B tools/benchmark_inspection.py $old $new --batch 24 --sample-bytes 8192 --runs 2
python -B tools/benchmark_inspection.py $old $new --batch 24 --sample-bytes 8194 --runs 2
python -B tools/stress_recovery.py $new --jobs 16 --mib 24 --checkpoint-exe $old
cargo test --locked --all-features --all-targets
cargo clippy --locked --all-features --all-targets -- -D warnings
cargo check --locked --no-default-features --all-targets
cargo test --locked --no-default-features --all-targets
cargo clippy --locked --no-default-features --all-targets -- -D warnings
```
