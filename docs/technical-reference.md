# UFD technical reference

This guide covers the source on the main branch. For the desktop quick start, see the [project README](../README.md).

## Downloads and protocols

| Area | Support |
| --- | --- |
| HTTP files | Native HTTP/1.1 and HTTP/2, connection reuse, adaptive ranges, redistribution of slow ranges, resume, and SHA-256 checks. Trusted SHA-256 digests allow distribution across compatible mirrors. |
| Other file protocols | WebDAV listings and downloads, IPFS through an HTTP gateway, and FTP, FTPS, SFTP, and HTTP/3 through a compatible curl build. SFTP checks `UFD Files/trust/known_hosts`. |
| BitTorrent | Native v1 and v2 torrents, magnet links, and HTTP(S) web seeds. Hybrid torrents use the v2 path. The optional aria2 v1 path supports FTP web seeds. |
| Media | Unencrypted on-demand HLS and common static single-period DASH, with bounded prefetching and segment checkpoints. Compatible MP4 video and audio can be merged natively. FFmpeg handles precise clips, transcoding, and previews. |
| Websites | Same-origin crawling respects `robots.txt`, with up to 2,048 pages and a depth of 10 per run. Offline copies retain static content, available styles, local links, and attachments. |

UltraFast starts with six connections for eligible range downloads and tests one additional connection at a time, up to 64. Same-origin jobs share a connection budget, the engine honors `Retry-After`, and spare workers can take over part of a slow range.

Repeat `--bind-address` to supply local interface addresses for an HTTP transfer. UFD probes available routes and considers latency, throughput, and failures. Job records expose actual time spent in each phase through `elapsed_ms`.

## Command line

Source builds produce `ufd`. In the examples below, substitute `ufd-cli.exe` on Windows or `./ufd-cli` on macOS and Linux when using a release archive. Review the usage policy before running downloads. This source tree uses policy v3. For an older binary, use the version printed by that binary.

```text
ufd policy show
ufd security
ufd policy accept --version 3
ufd get https://example.com/file.zip --mode ultra-fast
ufd get https://example.com/file.zip --mirror-url https://mirror.example.com/file.zip --sha256 SHA256
ufd resolve https://github.com/owner/repository/releases
ufd get https://example.com/video.mp4 --original-audio
ufd get https://example.com/video.mp4 --clip 72 90 --audio
ufd get https://example.com/video.mp4 --merge-audio https://example.com/audio.m4a
ufd crawl https://example.com/materials --depth 2
ufd mirror https://example.com/materials --output ./materials-offline
ufd mirror https://example.com/materials --rendered-html ./page.html --output ./rendered-offline
ufd jobs
ufd resume TASK_ID
ufd cache --clear
```

Use `--mode lite`, `--mode balanced`, or `--mode ultra-fast` independently of the security setting. Reauthorize local network access when resuming a job that needs it with `ufd resume TASK_ID --allow-private`. Source links with query parameters are omitted from resumable records. Supply the link again using `ufd resume TASK_ID --source URL`.

UFD keeps data in `UFD Files` beside the executable. The macOS app and its CLI launcher use `~/Library/Application Support/UFD/UFD Files` to keep the app bundle intact. Use `--data-dir` before the command to select a different location and use the same location for policy acceptance and subsequent jobs. Completed files go in `Downloads` by default. `staging` holds partial or pending files, `quarantine` holds isolated files, and `cache` can be cleared independently.

## Web assets and optional components

The Rust engine reads media tags, structured data, player configurations, and feed attachments. The Windows WebView2 picker and the browser extension can also collect assets from a live page. The extension can save an offline snapshot of rendered content, including open shadow roots. Offline copies retain native HTML controls. Site scripts, cross-origin embeds, and files requiring a signed-in session remain subject to browser and service permissions.

Basic discovery and compatible MP4 merging are built in. On Windows x64, **Settings → Components and connections** offers **Enable more sites** for yt-dlp and QuickJS-NG, and **Transcoding and clips** for FFmpeg tools. UFD verifies optional component downloads and stores them in `UFD Files/components`. The CLI commands `ufd components` and `ufd media-support --install --pack resolver` show and add tools. Use the `processing` pack for FFmpeg tools or `all` for both packs.

**RTX Upscale** on a completed video supports 2×, 3×, 4×, or an aspect-preserving target up to 4K on supported Windows x64 hardware. The speed presets change the processing cap. The chosen model and encoding quality apply across presets. The feature needs compatible NVIDIA RTX drivers, NVEncC, and FFprobe.

## File checks

Run `ufd security` to see the active policy, selected worker, scanner availability and inspection limits in JSON. This command performs no scan. An installed scanner can be stopped or unable to return a result.

- Standard checks file headers, suspicious names and ZIP structure. A limited archive inspection appears in the queue and in the optional `archive_inspection` field on a job. Its counters describe sampled headers. Other members may remain unexamined.
- The Windows desktop and CLI run the inspector in an AppContainer. Linux and macOS pass an open, read-only file to a separate process. They currently have no supported external scanner, so Enhanced mode keeps files pending there.
- Choose Microsoft Defender or ESET under **Settings → Transfer and security → Scanners and session permissions** on Windows. Every selected scanner must report success before delivery. Cloud protection and sample submission follow the device policy.
- Enhanced security also holds files when no supported scanner is selected or when archive inspection is incomplete. A request cannot lower the saved security level. Retrying a task preserves its earlier requirements.
- For `awaiting-scan`, check the reason, restore the required scanner, then choose **Check again** or use `ufd resume TASK_ID`. Quarantined files are withheld. UFD never opens them automatically.

See the [resource limits and verification results](hypershield-0.5.0.md) and [usage policy](../USAGE-POLICY.md).

## Build and test

Build the native CLI with a supported Rust toolchain. The desktop app uses C#, .NET 10, and Avalonia.

```sh
cargo build --locked --release --bin ufd
cargo fmt --all -- --check
cargo test --locked --all-features --all-targets
cargo clippy --locked --all-features --all-targets -- -D warnings
cargo check --locked --no-default-features --all-targets
```

On Windows x64 with the .NET 10 SDK, build the portable archive and its checksums from the repository root.

```powershell
dotnet restore desktop/Ufd.Desktop.csproj --locked-mode -r win-x64 -p:SelfContained=true
./tools/package.ps1 -Offline
```

- [Adaptive benchmark](../tools/benchmark_adaptive.py) compares start-up, the last 5%, and repeat downloads against the same loopback server.
- [Recovery stress test](../tools/stress_recovery.py) checks truncated responses, recovery from a saved checkpoint, and concurrent jobs.
- [Headless desktop smoke tests](../tools/smoke_headless.py) exercise the real Avalonia controls and packaged core without using the foreground desktop.
- [Delivery checks](../tools/smoke_security.py) test release, quarantine, scanner failure, archive limits and restart using disposable files.
- [Windows inspection benchmark](../tools/benchmark_inspection.py) measures worker startup, process-tree CPU time, memory and I/O.

## Integrations

If you link `ufd_core` or run the CLI as part of a product or hosted service you provide to others, follow the [attribution requirements](../LICENSE). See the [credit examples](../README.md#license-and-credit) for integrations and forks.

The SDK entry points are `Store`, `Engine`, `DownloadRequest`, and `ProgressHandler`. `Engine::id` lets the UI associate state with a task before it starts. `Engine::download` and `Engine::resume` accept a `CancellationToken`. `Engine::discover` and `Engine::crawl` list candidate resources.

WASM plugins run with memory and instruction budgets and require an exact allowed domain and pinned SHA-256 digest. Plugins export `memory`, `alloc(i32) -> i32`, and `resolve(i32, i32) -> i64`. They receive UTF-8 JSON containing `url` and `html`, and return `Discovery` JSON. The upper 32 bits of the result hold the address, and the lower 32 bits hold the length.

For update verification, put the trusted Ed25519 public key in `UFD Files/trust/update.pub` as 32 bytes encoded in hexadecimal. The hexadecimal signature covers the original JSON bytes of `UpdateManifest`. `ufd verify-update` checks the signature, target, length, hash, and highest known build number.

For agent use, see the [Codex skill setup](../skills/ufd/SKILL.md).
