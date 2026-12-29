# UFD technical reference

This guide covers UFD 0.8.0. For the desktop quick start, see the [project README](../README.md).

## Flow

**In-progress previews.** The queue can offer In Focus for an original single-source HTTP(S) range transfer with a supported MP4-family file extension and index. Jobs with a pinned full-file SHA-256 wait for completion. A seek moves missing ranges ahead of ordinary pending work without preempting active writes. Reads wait for the covered blocks to be flushed and hashed. A temporary window of up to 30 seconds is checked before decoding. This is a sampled preview with separate audio audition, not continuous streaming. FFmpeg and ffprobe are optional dependencies. A pause, fallback or invalid index can end the session. Reopen the file after completion.

**Remote ZIP.** The desktop requests a directory by byte range with a strong ETag and rechecks the selection when downloading. Remote browsing requires a ZIP of at least 64 KiB and less than 4 GiB. Supported ZIP32 directories have at most 2,048 entries and occupy at most 2 MiB. Single-file extraction accepts regular, unencrypted stored or deflated entries of up to 12 MiB compressed and 32 MiB expanded, with a maximum expansion ratio of 128. UFD checks the local header and CRC before normal file inspection. Only the leaf name is used for output. Use the ordinary archive download for unsupported entries. Rust callers that construct `DownloadRequest` by struct literal should set `zip_member` to `None` for ordinary downloads.

**Workspace.** Explicit saves create versioned JSON snapshots in `UFD Files/Workspaces`. They contain HTTPS references, titles, output names and supported edit choices. Local paths, browser sessions and links with credentials, queries or fragments are excluded. A private token embedded in an otherwise ordinary URL path may be indistinguishable from a file name. Save only public references. Restoring merges items into the basket without starting transfers.

**Selected text.** The Windows embedded picker exports selectable page text in the rectangle on request. Generated PDFs contain text only. Canvas drawings and text baked into images require another source. The offline page command uses the public mirror path with one page and no linked-page traversal.

## Downloads and protocols

| Area | Support |
| --- | --- |
| HTTP files | Native HTTP/1.1 and HTTP/2, connection reuse, adaptive ranges, redistribution of slow ranges, resume, and SHA-256 checks. Trusted SHA-256 digests allow distribution across compatible mirrors. |
| Other file protocols | WebDAV listings and downloads, IPFS through an HTTP gateway, and FTP, FTPS, SFTP, and HTTP/3 through a compatible curl build. SFTP checks `UFD Files/trust/known_hosts`. |
| BitTorrent | Native v1 and v2 torrents, magnet links, and HTTP(S) web seeds. Hybrid torrents use the v2 path. The optional aria2 v1 path supports FTP web seeds. |
| Media | Unencrypted on-demand HLS and common static single-period DASH, with bounded prefetching and segment checkpoints. Compatible MP4 video and audio can be merged natively. FFmpeg handles precise clips, transcoding, and previews. |
| Websites | Same-origin crawling respects `robots.txt`, with up to 2,048 pages and a depth of 10 per run. Offline copies retain static content, available styles, local links, and attachments. |

UFD adjusts the number of concurrent HTTP range requests as a download runs. HTTP/2 can carry multiple requests on one connection. The Tokio thread pool stays in place.

| Mode | Initial ranges on a new route | Maximum ranges per transfer | Maximum prefetched segments per media track |
| --- | ---: | ---: | ---: |
| Lite | 2 | 2 | 2 |
| Balanced | 4 | 8 | 4 |
| UltraFast | 6 | 64 | 6 |

The scheduler measures total useful bytes per second. It tries one more request at a time, checks sustained slowdowns, and restores a lane if reducing concurrency hurts throughput. When a range retires early, the writer keeps its prefix and only the unassigned suffix goes back into the queue. Slow ranges can also share their remaining work with idle workers near the end of a transfer.

Single-source UltraFast downloads from the same origin share a budget. Within one running core, a confirmed route can guide the next download for up to five minutes. A slow route can start below six. Throttling clears the hint. HLS and DASH adjust each track's prefetch depth by draining queued segments in order. The scheduler does not control external tools or peer-to-peer connections.

A partial response needs a suitable validator or a trusted final SHA-256 before UFD combines ranges. With neither, UFD requests one complete response. Transient interruptions can resume a validated range at the next unwritten byte. A server that caps ranges can return shorter, contiguous pieces. UFD checks offsets, size and identity and honors `Retry-After`. Full responses with forced gzip or zlib-wrapped deflate are bounded to 512 MiB decoded, with an expansion guard. Brotli responses are limited to 8 MiB. Smaller user limits still apply.

File links can include [GitHub release assets](https://docs.github.com/en/repositories/releasing-projects-on-github/linking-to-releases), GitHub and Hugging Face file pages, and public [Hugging Face Hub](https://huggingface.co/docs/huggingface_hub/en/package_reference/hf_api) model, dataset and Space subfolders. Listing results are bounded to 512 files. For large trees, open a subfolder to narrow the results.

Repeat `--bind-address` to supply local interface addresses for an HTTP transfer. UFD probes available routes and considers latency, throughput, and failures. Job records expose actual time spent in each phase through `elapsed_ms`.

## Command line

Source builds produce `ufd`. In the examples below, substitute `ufd-cli.exe` on Windows or `./ufd-cli` on macOS and Linux when using a release archive.

Review the [usage policy](../USAGE-POLICY.en.md) before starting a task. Run `ufd policy show --summary` for the five key points or `ufd policy show` for the complete terms. Both use the saved interface language. Append `--language en`, `--language fr` or `--language zh-CN` to choose a version without changing your settings.

Only if you agree to the full policy, run `ufd policy accept --version 4` for this release. For another build, check the version in its own policy first. Reading the policy never records acceptance. The desktop and CLI share one local record per data directory. The record contains the version, confirmation time and a SHA-256 digest of the three policy texts in the order zh-CN, en, fr, separated by NUL bytes with line endings normalized to LF. A version or digest mismatch requires a new decision. Switching languages does not.

```text
ufd security
ufd get https://example.com/file.zip --mode ultra-fast
ufd get https://example.com/file.zip --mirror-url https://mirror.example.com/file.zip --sha256 SHA256
ufd resolve https://github.com/owner/repository/releases
ufd get https://example.com/video.mp4 --original-audio
ufd get https://example.com/video.mp4 --clip 72 90 --audio
ufd get https://example.com/video.mp4 --merge-audio https://example.com/audio.m4a
ufd get https://example.com/video.mp4 --clip 9 11 --export video --output ./excerpt.mp4
ufd get https://example.com/video.mp4 --clip 9 11 --export frame --output ./still.png
ufd get https://example.com/captions.vtt --clip 9 11 --export subtitles --output ./excerpt.srt
ufd crawl https://example.com/materials --depth 2
ufd mirror https://example.com/materials --output ./materials-offline
ufd mirror https://example.com/materials --rendered-html ./page.html --output ./rendered-offline
ufd jobs
ufd resume TASK_ID
ufd cache --clear
```

Use `--mode lite`, `--mode balanced`, or `--mode ultra-fast` independently of the security setting. Reauthorize local network access when resuming a job that needs it with `ufd resume TASK_ID --allow-private`. Source links with query parameters are omitted from resumable records. Supply the link again using `ufd resume TASK_ID --source URL`.

UFD keeps data in `UFD Files` beside the executable. The macOS app and its CLI launcher use `~/Library/Application Support/UFD/UFD Files` to keep the app bundle intact. Use `--data-dir` before the command to select a different location and use the same location for policy acceptance and subsequent jobs. Completed files go in `Downloads` by default. `staging` holds partial or pending files, `quarantine` holds isolated files, and `cache` can be cleared independently.

Use `--source-page https://example.com/watch` with a temporary HTTP asset URL to allow a fresh lookup on an eligible network or HTTP failure. The desktop supplies the originating page for web assets. The lookup runs once per transfer attempt, bypassing the page cache. It accepts a unique match after removing recognized signature parameters, or a file with a matching trusted SHA-256. An unrelated path or a different quality setting does not establish identity. UFD keeps the referring page in memory. After a restart, a new link may still be required.

## In Focus

The time range is in seconds, including the start and excluding the end. With the timeline focused, use the arrow keys to step and **I** and **O** to mark boundaries. The step uses the reported frame rate. On variable-frame-rate material it is approximate. Loop playback decodes short silent previews at up to 12 fps. **Listen** plays audio separately using FFplay.

Scroll over the timeline to zoom around the pointer. Hold **Shift** while scrolling or drag with the middle button to pan. Use the slider or **+** and **−** to zoom around the playhead, **Fit selection** to frame the current cut, and **0** or **Fit entire timeline** for the full source. The lower ruler always shows the entire source. Zoom and pan leave the marked times unchanged. The filmstrip and waveform cover up to 30 seconds at a time. Click a different part of the overview to preview that part.

| `--export` | Output for each range |
| --- | --- |
| `video` | MP4. Pass `--merge-audio URL` for a separate audio track. |
| `audio` | MP3 |
| `frame` | PNG at the start of the range |
| `gif` | Up to 60 seconds, 12 fps, at most 640 pixels wide |
| `subtitles` | SRT with intersecting cues clipped and retimed to start at zero |

The desktop holds up to 32 ranges per item and 256 items in the session basket. Add files from other pages, then name or categorize them in the basket. A category is one subfolder under the configured output. Removing an entry leaves existing files alone.

Native text readers support common SRT, WebVTT, ASS/SSA dialogue, LRC, SBV, clock-based TTML, BCC and JSON3 cues. They keep plain text and timing. Styles and image subtitles are outside this path. External text tracks are limited to 2 MiB and 20,000 cues. Embedded text extraction uses FFmpeg.

For a remote timeline, UFD limits a media input to 96 MiB. For selections up to five minutes, it can read ordinary MP4 sample tables over HTTP with matching byte ranges and a strong ETag. It starts at a decode point and remuxes a compact input for inspection. For continuous HLS and DASH timelines, UFD keeps the initialization data and fetches segments covering the selection. When DASH track boundaries differ, it can use the declared presentation clocks and FFmpeg stream copy to align the tracks. A full-file hash, an unsupported index or a discontinuity can require the whole input. A changed validator stops the indexed transfer. A preview that cannot fit the limit may still be saved using manual times.

### Pictures, documents and archives

Choose **In Focus** in the asset list, basket or a completed download. **Import local files** adds files to the asset list. The eye icon remains a separate quick preview with a 4 MiB input limit.

| Source | What you can select |
| --- | --- |
| PNG, JPEG, WebP, GIF, BMP, ICO, TIFF, QOI, PNM | A rectangle in the oriented source image. Animated inputs use the first frame. The preview fits within 1,440 pixels per side. Export uses source pixels. |
| AVIF and HEIF, including HEIC | UFD first tries the Windows system codec where available. For a standalone file it can also use an installed FFmpeg build with the required decoder. The fallback reads one frame from a pipe and times out after 15 seconds. Windows also supports JPEG XR via its system codec. |
| SVG and TTF, OTF, TTC, OTC | A rasterized shape or a specimen drawn from font outlines. On Windows, WOFF and WOFF2 can be unpacked using DirectWrite. The editor does not install fonts. SVGs with scripts, linked images or unsupported elements open as plain source text when readable. |
| PDF on Windows | A page rendered by the system PDF decoder, up to 3,200 pixels on the long side. No OCR or password entry. |
| Plain text, Markdown, CSV, JSON and source code | A passage or the whole current page. The reader accepts UTF-8, BOM-marked UTF-16 and a GB18030 fallback. It normalizes line endings and saves UTF-8 TXT. |
| DOCX, PPTX, XLSX, OpenDocument and EPUB | Extracted text and supported embedded images. Spreadsheet values use tab separators and cached results. The reader does not calculate formulas or reproduce page layouts. |
| ZIP and CBZ | Individual supported images and text entries. The reader never uses an archive member name as an output path. |
| KRA, ORA, Sketch and KMZ | Embedded composite previews, supported raster images and KML source where present. UFD does not render proprietary design layers or fetch external resources. |

Drag to select, scroll to zoom, and drag with the middle button to pan. The arrow keys move a rectangle by one source pixel. Hold **Shift** to move ten pixels. **Esc** cancels a drag. In the reader, **Ctrl+F** (**⌘F** on macOS) searches the current page. Use **Enter** and **Shift+Enter** to cycle through matches.

Opening an item reads a complete inspected snapshot, up to 32 MiB. Text and XML inputs are limited to 4 MiB each. Pages hold up to 512 lines or 32,768 Unicode code points with grapheme boundaries preserved. The picker holds up to 2,048 items. Raster decoding is limited to 16,384 pixels per side, 24 megapixels and 96 MiB of decoded pixels. For files that exceed these limits, use **Save original**.

Each queued selection records the source SHA-256 and coordinates. Immediate export can reuse a matching remote snapshot. A later download must match the digest before extraction. The queue checks the output before delivery.

## Web assets and optional components

On Windows, **Web view** uses the installed WebView2 runtime on demand. The address bar shows the current site. User-initiated HTTP(S) pop-ups open in the same view. Websites that depend on a separate opener window may fail. UFD does not automate authentication, save passwords, export the cookie jar or pass signed-in browser sessions to downloads. Media URLs may themselves grant temporary access. Treat your task history accordingly.

**Private** uses an InPrivate profile per view. **This session** reopens a dedicated profile until UFD exits. **Stay signed in** uses a persistent profile under `UFD Files/web/remember`. Websites control cookie expiry. Closing the web view ends private browsing. Switching tabs only hides the view. Disposable profile folders are cleaned on exit, with a retry on the next use after an interrupted exit. Clear the current origin or profile from the shield panel. Clearing an origin may leave accounts on other sign-in domains intact.

**Live assets** observes page changes in an isolated script world. It groups updates and prioritizes selected items, attachments and recently changed links. Each snapshot passes at most 96 candidates to the Rust validator. Searching by name or host preserves checked items. The picker pauses handoff on recognized login callbacks. Virtualized lists, cross-origin frames and unsupported players can limit discovery. Manual selection remains available.

**HyperShield Web** selects the WebView2 tracking prevention level, denies permission requests and routes supported attachments to the material list for confirmation. Optional [plugins](../Plugins/) match host suffixes on secondary requests. They cannot execute code. Filters are independent of tracking prevention. The shield counts matched requests only. Shared domains and inline advertising limit accuracy.

The Plugins tab retrieves an Ed25519-signed catalog from GitHub on demand. UFD can display a previously verified or bundled catalog offline. The Rust UltraFast transfer engine fetches versioned datasets with a byte cap, SHA-256 check and schema validation. Updates retain the last verified pack for manual rollback. Disabling unloads rules and uninstalling removes the installed pack and its rollback copy. The maintainer utility `tools/sign_web_catalog.py` requires Python with cryptography on Windows. Use a strictly increasing revision and the original account’s DPAPI-protected signing key. Keep that key outside releases and version control.

The Rust engine reads media tags, structured data, player configurations, and feed attachments. The Windows WebView2 picker and the browser extension can also collect assets from a live page. The extension can save an offline snapshot of rendered content, including open shadow roots. Offline copies retain native HTML controls. Site scripts, cross-origin embeds, and files requiring a signed-in session remain subject to browser and service permissions.

Basic discovery and compatible MP4 merging are built in. On Windows x64, **Settings → Components and connections** offers **Enable more sites** for yt-dlp and QuickJS-NG, and **Transcoding and clips** for FFmpeg tools. UFD verifies optional component downloads and stores them in `UFD Files/components`. The CLI commands `ufd components` and `ufd media-support --install --pack resolver` show and add tools. Use the `processing` pack for FFmpeg tools or `all` for both packs.

During setup the desktop shows the current step and elapsed time across pages. Download progress counts compressed bytes. Extraction progress counts the unpacked files as UFD verifies them. The next step shows which file is undergoing security checks. Wait for the ready message before using a new component.

**RTX Upscale** on a completed video supports 2×, 3×, 4×, or an aspect-preserving target up to 4K on supported Windows x64 hardware. The speed presets change the processing cap. The chosen model and encoding quality apply across presets. The feature needs compatible NVIDIA RTX drivers, NVEncC, and FFprobe.

## File checks

Run `ufd security` to see the active policy, selected worker, scanner availability and inspection limits in JSON. This command performs no scan. An installed scanner can be stopped or unable to return a result.

- Standard checks file headers, suspicious names and ZIP structure. A limited archive inspection appears in the queue and in the optional `archive_inspection` field on a job. Its counters describe sampled headers. Other members may remain unexamined.
- The Windows desktop and CLI run the inspector in an AppContainer. Linux and macOS pass an open, read-only file to a separate process. They currently have no supported external scanner, so Enhanced mode keeps files pending there.
- Choose Microsoft Defender or ESET under **Settings → Transfer and security → Scanners and session permissions** on Windows. Every selected scanner must report success before delivery. Cloud protection and sample submission follow the device policy.
- Enhanced security also holds files when no supported scanner is selected or when archive inspection is incomplete. A request cannot lower the saved security level. Retrying a task preserves its earlier requirements.
- For `awaiting-scan`, check the reason, restore the required scanner, then choose **Check again** or use `ufd resume TASK_ID`. Quarantined files are withheld. UFD never opens them automatically.

See the [resource limits and verification results](hypershield-0.5.0.md), [policy design and regional references](usage-policy-review.md) and the policy in [English](../USAGE-POLICY.en.md), [简体中文](../USAGE-POLICY.md) or [Français](../USAGE-POLICY.fr.md).

## Build and test

Build the native CLI with a supported Rust toolchain. The desktop app uses C#, .NET 10, and Avalonia.

```sh
cargo build --locked --release --bin ufd
cargo fmt --all -- --check
cargo test --locked --all-features --all-targets
cargo clippy --locked --all-features --all-targets -- -D warnings
cargo check --locked --no-default-features --all-targets
```

Use the exact .NET SDK version in [global.json](../global.json) for desktop builds. The SDK selects the ILLink package recorded in the NuGet lock file. Update both together. On Windows x64, build the portable archive and its checksums from the repository root.

```powershell
dotnet restore desktop/Ufd.Desktop.csproj --locked-mode -r win-x64 -p:SelfContained=true
./tools/package.ps1 -Offline
```

- [Adaptive benchmark](../tools/benchmark_adaptive.py) compares start-up, the last 5%, and repeat downloads against the same loopback server.
- [Variable bandwidth benchmark](../tools/benchmark_dynamic.py) samples real response concurrency on a local server. Use `python -B tools/benchmark_dynamic.py path/to/old/ufd path/to/new/ufd --strict --repeats 3` to alternate builds and verify the published SHA-256. The default case penalizes excess concurrency between seconds 3 and 12. Use `--case cold` to start congested, `--case steady` for a control, or `--case waves` to test two slowdowns and two recoveries during one download. `--case wide` changes the best response count from 16 to 5 and back, with sparse bursts while overloaded. `--mirrors` tests two origins sharing a bottleneck. `--restart` interrupts a temporary UltraFast process and verifies that no resumed request overlaps a saved range.
- [HTTP recovery cases](../tools/benchmark_recovery.py) cover interrupted responses, capped or ignored ranges, missing validators, busy origins and mirror fallback. `--negative` also checks that bad offsets, changed validators, short files, login pages and checksum mismatches never reach the requested destination.
- [Media regression benchmark](../tools/benchmark_segments.py) checks ordering and retries. Add `--dual --adaptive` for separate audio tracks and a long playlist under changing load. FFmpeg builds the fixtures. For split tracks, place ffprobe beside FFmpeg. The test compares each HLS and DASH packet's SHA-256, presentation time and decode time with the source fragments. It reports older builds with different playback timelines separately.
- [Recovery stress test](../tools/stress_recovery.py) checks truncated responses, recovery from a saved checkpoint, and concurrent jobs.
- [Headless desktop smoke tests](../tools/smoke_headless.py) exercise the real Avalonia controls and packaged core without using the foreground desktop.
- [Delivery checks](../tools/smoke_security.py) test release, quarantine, scanner failure, archive limits and restart using disposable files.
- [Windows inspection benchmark](../tools/benchmark_inspection.py) measures worker startup, process-tree CPU time, memory and I/O.

### Exercise Flow locally

Run `python3 -B tools/smoke_flow.py "$CLI"` with FFmpeg and ffprobe on PATH. This generates a disposable video and archive on loopback. It tests seeking during transfer, byte coverage, final SHA-256, recovery of the preview source across a restart, partial ZIP extraction and rejection of an archive that changed after selection.

After restoring the headless project, run `python3 -B tools/smoke_headless.py "$CLI" --flow` to exercise workspace restore, both themes, the mini window and the ZIP menu. For the real extension and the shared picker script use `--visual-browser "$CHROME" --node "$NODE"` with a packaged CLI and the matching extension. Run desktop builds serially when sharing an Avalonia intermediate directory.

### Exercise In Focus locally

The following checks use short synthetic media and disposable loopback servers. Set `CLI` to a built UFD binary and `FFMPEG` to a local FFmpeg executable with FFprobe beside it.

```sh
python3 -B tools/smoke_refresh.py "$CLI"
python3 -B tools/smoke_materials.py "$CLI" --ffmpeg "$FFMPEG"
python3 -B tools/smoke_focus.py "$CLI" --ffmpeg "$FFMPEG"
python3 -B tools/smoke_focus_assets.py "$CLI"
```

To exercise the actual Avalonia controls offscreen, restore the test project in `tools/desktop-headless`. Append `--dotnet dotnet --focus-language fr` to the video check or `--dotnet dotnet --language fr` to the document check. The other locale options are `zh-CN` and `en`.

## Integrations

If you link `ufd_core` or run the CLI as part of a product or hosted service you provide to others, follow the [attribution requirements](../LICENSE). See the [credit examples](../README.md#license-and-credit) for integrations and forks.

The SDK entry points are `Store`, `Engine`, `DownloadRequest`, and `ProgressHandler`. `Engine::id` lets the UI associate state with a task before it starts. `Engine::download` and `Engine::resume` accept a `CancellationToken`. `Engine::discover` and `Engine::crawl` list candidate resources.

WASM plugins run with memory and instruction budgets and require an exact allowed domain and pinned SHA-256 digest. Plugins export `memory`, `alloc(i32) -> i32`, and `resolve(i32, i32) -> i64`. They receive UTF-8 JSON containing `url` and `html`, and return `Discovery` JSON. The upper 32 bits of the result hold the address, and the lower 32 bits hold the length.

For update verification, put the trusted Ed25519 public key in `UFD Files/trust/update.pub` as 32 bytes encoded in hexadecimal. The hexadecimal signature covers the original JSON bytes of `UpdateManifest`. `ufd verify-update` checks the signature, target, length, hash, and highest known build number.

For agent use, see the [Codex skill setup](../skills/ufd/SKILL.md).

## Beyond Links

Use the [discovery pack guide](../Plugins/AUTHORING.md) for the offline parser comparison, permission model and CLI examples. Website rules and discovery packs participate in the page cache key. An explicit refresh bypasses the cached page. Embedded players inherit enabled rules, matched against each document’s own host. The native parser follows up to three declared player or feed references per level for two levels. It reads static data-sources, data-plyr-config and data-player-config JSON without running page scripts. The integrated view runs in a separate session. When the live page is hidden, UFD requests a lower WebView2 memory target if the installed runtime supports it. Returning restores the normal target without requiring a page reload. Image group selection uses visible siblings inside a gallery container. The player shortcut only offers declared captions and posters.

When a frame is missing a source, the native parser can read static player declarations from scripts on that frame's own origin. The entire frame tree shares a budget of two additional script requests. A direct media response is classified by its headers. The parser does not run the scripts.

On a same-page refresh the desktop first matches the exact asset and companion URLs. For recognized temporary signatures it can also match a unique pair by stable address, other query parameters, media type and title. Opaque signed endpoints without a recognized extension or object ID are excluded from this fallback. Conflicting sizes or a lost or changed known digest require another selection. The match only restores a checkmark. Transfers still use the refreshed URL and follow the usual integrity checks.

Native page discovery returns up to 1,024 assets. Concurrent reads share the same in-flight native resolution only for matching URLs, rule sets, network permissions and refresh modes. Signed query links stay out of the five-minute disk cache. A fresh request after completion resolves them again.

The desktop builds list rows and thumbnail bands near the viewport and opens save menus on demand. Groups, search, range selection and download actions use the original asset indices. The selection survives scrolling and switching layouts. Choosing the thumbnail grid can fetch visible images and video posters. Hovering in the list requests a still after a short delay. One inspected image request runs at a time, limited to 4 MiB, and new previews yield to active jobs. A missing poster keeps its type icon. Size totals separate known source bytes from unknown lengths and converted or paired tracks.

The desktop checks explicit Unix expiry timestamps and dated Amazon and Google URL lifetimes. Expiry is a hint to refresh the original page, never a reason to grant access. When a file has already entered the queue its job is retried separately. Batch retry excludes files held for inspection, quarantined items and jobs that require webpage selection.

The task queue keeps progress for every job and builds up to 12 job cards per page. Search matches file names within the active filter. Network totals and batch actions cover all eligible jobs across pages. Use Ctrl+F (⌘F on macOS) to focus search in Downloads or Assets and Esc to clear it.

For a repeatable desktop memory check, run `python tools/smoke_headless.py PATH_TO_CLI --dotnet PATH_TO_DOTNET --footprint` after restoring the headless test project. This uses the current desktop source with a temporary profile and a 1,000-item loopback page. It reports working set, private memory, managed heap, cumulative allocations and control counts for the offscreen test process. The core process is separate. Only the final retained-memory diagnostic forces collection. Leave screenshot capture off for memory comparisons.

Desktop collections preserve up to 16 directory levels from recognized GitHub raw, Hugging Face resolve and Internet Archive file routes. Numbered model parts are grouped by host, directory, model stem, format and expected count. The count is a filename check, not proof that the model can run. An existing unverified file blocks that collection item. Choose a different folder for new revisions. The optional page watch compares URLs, byte sizes and published SHA-256 digests. It runs while the current collection view is open and never queues downloads.

To opt in to 30-minute route hints across processes, run `ufd settings --route-history true`. To forget saved hints, use `ufd settings --route-history false`. The bounded cache keeps at most 32 public HTTPS origin hashes, timestamps, confirmed lane counts and transfer rates. A hash is not anonymous. LAN-enabled jobs, explicit local bindings and multiple-source transfers are excluded. Hints shorten early sampling windows and decay toward the ordinary starting range. Existing in-memory tuning remains available.

An optional `insights` object describes the last direct HTTP transfer in each job. Peak tasks include outstanding range work and need not equal TCP connections. The best rate is a sample, not end-to-end throughput. A zero sample can mean the file finished before the first complete window. Stream manifests and local operations may only have phase timings.

Run `python -B tools/smoke_beyond_links.py PATH_TO_CLI` against a packaged binary to exercise discovery packs, offline import, local authoring and collection delivery in a temporary profile.
