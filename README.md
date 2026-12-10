# Ultrafast Download

UFD is a portable downloader and web asset tool for personal use and sharing with friends. It combines a native Rust download engine, a lightweight desktop app, a command-line interface, and web asset discovery. The source is available under the PolyForm Noncommercial 1.0.0 license.

## Getting started

Download the Windows x64 ZIP from [GitHub Releases](https://github.com/TheTXSY/Ultrafast-Download/releases/latest). Extract the entire archive and run `UFD.exe`. Read and accept the usage policy when prompted.

Paste a webpage URL and choose **Find assets** to open the asset picker. Filter the results by video, audio, images, or files, then select the items you want to download. Use an item's **Save** menu to keep the original file, extract audio, or save a clip. For a direct file URL, choose **Download directly**.

The desktop app supports Simplified Chinese, English, and French. Choose a language before reading the policy on first launch, or change it later under **Settings → Appearance and storage → Interface language**. Changes made in Settings apply the next time UFD starts. The in-app webpage picker follows the desktop language, and the browser extension follows the browser's language.

```powershell
dotnet restore desktop/Ufd.Desktop.csproj --locked-mode -r win-x64 -p:SelfContained=true
./tools/package.ps1 -Offline
./dist/UFD-0.3.4-x86_64-pc-windows-msvc/UFD.exe
```

The desktop app uses C#, Avalonia 12, and .NET 10. Its interface uses native controls, curves, and animations. Windows and Linux (X11) prefer Vulkan, and macOS prefers Metal. Software rendering is available on all three platforms. Use `UFD.exe --renderer software` to force software rendering, or `--renderer vulkan` on Windows or X11 to test the Vulkan path by itself. The Windows portable package includes the .NET runtime. Building it requires the .NET 10 SDK. Keep the app, `ufd-cli.exe`, and the rendering libraries in the same directory.

Press `Ctrl+L` (`⌘L` on macOS) from any page to focus the link field and select its contents. Press Enter to find assets. `Alt+1` through `Alt+4` open Downloads, Assets, Collect, and Settings. Click an asset name or the space beside it to select it. After submitting a selection, choose **View queue** to see the jobs.

The progress bar shows total progress in dark teal and the data received over roughly the last second in light teal. Both segments animate as progress updates. The network dashboard shows UFD's aggregate download rate, the last 30 seconds of activity and its peak, and the number of active downloads. Narrow windows keep the rate and job count visible. Enable **Reduce motion** under **Settings → Appearance and storage** to limit animations. UFD also follows the Windows animation setting.

For downloads with a known file size, UFD estimates the remaining time from the recent transfer rate. RTX Upscale uses the encoder's progress and time estimate. The estimate clears when the job pauses or starts verification. Choose **Remove** to remove a completed or paused job from the desktop queue while keeping the downloaded file and resume data.

On the Assets page, choose **Preview** on a video to inspect a frame before downloading. Small files support seeking by time, large files are sampled near the beginning, and streams are sampled from their first few segments. Completed videos can be previewed by timestamp from the queue. For an upscale job, UFD can show the source and output side by side when the source is still available. Previews use the optional **Transcoding and clips** components and read saved videos from disk.

The desktop app communicates with the Rust engine over the child process's standard input and output. The standalone build and runtime require no Go installation. Closing the window cancels active work and waits for pending writes.

For HTTP downloads that support byte ranges, UltraFast starts with six connections and tests one additional connection at a time, up to 64. After two consecutive samples with throughput gains below 1%, it returns to the previous setting. Jobs on the same origin share a connection budget, and the engine honors the server's `Retry-After` header.

The CLI, Rust SDK, and desktop app share job state and file delivery rules. The commands below use `ufd`, the name of the binary built from source. The portable package uses `ufd-cli.exe`.

```text
ufd policy show
ufd policy accept --version 1
ufd get https://example.com/file.zip
ufd get https://example.com/file.zip --mirror-url https://mirror.example.com/file.zip --sha256 SHA256
ufd resolve https://github.com/owner/repository/releases
ufd get https://example.com/video.mp4 --clip 72 90 --audio
ufd get video.mp4 --clip 12 26
ufd get https://example.com/video.mp4 --merge-audio https://example.com/audio.m4a
ufd crawl https://example.com/materials --depth 2
ufd mirror https://example.com/materials --output ./materials-offline
ufd mirror https://example.com/materials --rendered-html ./page.html --output ./rendered-offline
ufd jobs
ufd resume TASK_ID
# Reauthorize local or private network access when resuming a job that needs it.
ufd resume TASK_ID --allow-private
ufd cache --clear
```

By default, UFD looks for `UFD Files` beside the executable. Use `--data-dir` to select another data directory. Finished files go in `Downloads` inside that directory unless you choose another location in Settings. `staging` holds partial files and files awaiting a scan, `quarantine` holds isolated files, and `cache` is separate. The portable app requires no installer or background service. Close UFD before moving the app and its data directory together.

## Capabilities

| Area | Support |
| --- | --- |
| File downloads | Native Rust HTTP/1.1 and HTTP/2, connection reuse, adaptive ranges, redistribution of slow ranges, resume, and SHA-256 verification. With a trusted SHA-256 digest, UFD can assign ranges across available sources and continue from a mirror if the primary source fails. |
| Other protocols | WebDAV listing and downloads, IPFS over an HTTP gateway, and FTP, FTPS, SFTP, and HTTP/3 through a compatible curl build. SFTP checks `UFD Files/trust/known_hosts`. The Rust engine handles BitTorrent v1 and v2 torrents, magnet links, and HTTP(S) web seeds. Hybrid torrents use the v2 data path. FTP web seeds can use the optional aria2 v1 compatibility path. |
| Media | Unencrypted on-demand HLS and common static single-period DASH with bounded prefetching and segment checkpoints. On restart, UFD rechecks the remote ETag and stored bytes for saved contiguous prefixes with a strong ETag. The native muxer supports compatible MP4 video and several audio formats. Precise clipping, transcoding, and preview use FFmpeg as needed. |
| Websites | Same-origin crawling respects `robots.txt`, with up to 2,048 pages and a depth of 10 per run. Offline mirrors preserve static structure, available styles, local links, and attachments. The mirror index is written last. |
| Download safety | File type, disguise, and ZIP checks, preservation of Windows origin markings, and separate staging and quarantine directories. Windows can delegate per-file scans to Microsoft Defender and ESET. Enhanced security requires all enabled scanners to finish, and holds files in staging when a scan times out, fails, or returns an inconclusive result. |
| Extensions and distribution | Rust SDK, restricted WASM site plugins, locally paired browser extension, Ed25519 update verification, locked builds, and SBOM generation. |
| Performance and hardware | Lite, Balanced, and UltraFast are independent of the security setting. Ordinary downloads run with standard user privileges. The optional Windows power helper can apply a temporary plan with a timeout and restore the previous plan. |

HTTP file downloads, media segments, and crawling share a per-engine connection limit with capacity reserved for interactive requests. When a server rate-limits requests, subsequent requests to that origin respect its backoff period. Repeat `--bind-address` on a standard HTTP download to supply local interface addresses. UFD probes available addresses and schedules work according to connection latency, throughput, and failures. Without a specified address, UFD uses the system's default route. The `elapsed_ms` field in CLI job records tracks actual time spent in each running phase.

An offline mirror saves the static DOM, images, audio, video, and attachments. Native HTML controls such as `details` still work offline. Stylesheets point to local copies of mirrored images, drop other image references, and can retain layout rules. Page and attachment redirects are subject to the same-origin and `robots.txt` rules. If renderable page source exceeds the aggregate size budget, UFD saves text and attachments.

The browser extension's **Save this page for offline viewing** captures the current rendered DOM, including asynchronously loaded content, open shadow roots, and the image sources currently selected by the browser. The Rust engine saves the snapshot under the `网页快照` subdirectory of Downloads and attempts to fetch explicitly referenced resources and public CDN files. Snapshots preserve static content and native HTML controls. Page scripts, server-dependent interactions, cross-origin embeds, and files that require a signed-in browser session cannot run or load in the archive. The extension uses the browser's existing rendering engine, so the portable package needs no bundled browser runtime.

**Find assets** uses Rust to look for media tags, structured data, player configuration, and attachments in RSS, Atom, and JSON Feed. Native discovery recognizes static media URLs in common JW Player, Video.js, Plyr, Hls.js, dash.js, Howler, and jPlayer configurations. It also reads typed sharing metadata and audio or video microdata, and checks declared oEmbed links and embedded players. If the page yields no audio or video candidates, UFD checks up to two referenced same-origin player scripts and prioritizes configuration files. The syntax parser is compiled into the engine. Media URLs generated only when an external script runs may still go undetected.

For Bilibili posts, UFD can list available public video and audio tracks. For YouTube, it first checks for readable formats provided directly by the public page. Available resolutions depend on what the site serves to anonymous visitors. For authorized Google Drive access, supply an access token through `UFD_GOOGLE_DRIVE_TOKEN`. Source links containing query parameters are omitted from resumable job records. Provide the source again after restarting with `ufd resume TASK_ID --source URL`.

## Desktop workflows and optional components

Copy a link or a share message containing a single link, then choose **Paste and download** on the Downloads page. Direct file URLs go to the queue and webpages open the asset picker. When the link field is already filled, the button reads **Download directly**. UFD reads the clipboard when you choose the paste action.

Basic webpage discovery, merging common H.264 MP4 video with a separate AAC audio track, and **Extract M4A audio** from compatible MP4 files are built into the Rust engine. Remuxing keeps the compressed audio and video data intact. To extract original audio from the CLI, use `ufd get LINK --original-audio`.

### NVIDIA RTX Upscale

On Windows x64, choose **RTX Upscale** on a completed video job. Select 2×, 3×, 4×, or an aspect-preserving fit within custom dimensions, up to 4K. Choose the RTX model and encoding quality separately. Lite caps processing at 24 fps, Balanced caps it at 60 fps, and Boosted removes the software cap. All three use the same processing parameters for a given model and quality setting.

RTX Upscale supports SDR content with a single video track in MP4, MOV, MKV, and WebM. It outputs HEVC in MKV and copies the audio tracks. On first use, UFD can download and verify the optional NVEncC components (about 59 MiB). It also requires FFprobe and a compatible NVIDIA RTX driver. Use an existing FFprobe installation or install it through **Transcoding and clips**. Save defaults for the model, quality, speed, and dimensions under **Settings → Advanced settings**. Individual jobs can override them.

```text
ufd get input.mp4 --nvidia-vsr --nvidia-scale 2 --nvidia-mode boosted
ufd get input.mp4 --nvidia-vsr --nvidia-resolution 2560x1440 --nvidia-model quality4 --nvidia-quality high
```

### Media components

**Settings → Components and connections** offers two independent options on Windows x64.

- **Enable more sites** downloads yt-dlp and QuickJS-NG, about 24.3 MiB in total. You can also enable it from the asset picker when an HTTPS page yields no readable media. If you opt into automatic installation at first launch, UFD can install the missing components once and resume discovery when it encounters a YouTube playback page or an empty asset list.
- **Transcoding and clips** is about 35.0 MiB. It supports MP3 export, precise clipping, previews, and containers outside the native media path.

UFD downloads these components from their publishers, verifies pinned SHA-256 digests, applies local file security checks, and stores them in `UFD Files/components`. Run `ufd media-support --install --pack resolver`, use `--pack processing` for the processing tools, or use `--pack all` for both.

Run `ufd components` to see which tools are available. Place trusted executables in `UFD Files/components` or use tools already on your system. FFmpeg requires `ffmpeg` and `ffprobe` with the codecs you need. Audio preview also uses `ffplay`. The curl build determines HTTP/3 and SFTP support.

BitTorrent connects directly to trackers and peers, including local addresses returned by those services. It requires `--allow-peer-upload` and `--allow-private`. Confirm session permissions again when resuming after a restart. Set a custom IPFS gateway with `ufd settings --ipfs-gateway URL` and supply a trusted SHA-256 digest if available.

### File scanning and power settings

Enable scanners under **Settings → Transfer and security → Scanners and session permissions**, or with `ufd settings --defender-scan true` and `ufd settings --eset-scan true`. Defender runs a custom scan on each file. If its service is disabled, permissions are insufficient, or the result is inconclusive, the file remains pending. Standard security also scans each file when a scanner is explicitly enabled. When both are enabled, both must pass.

Jobs remember which scanners they require. A job stays pending if a required scanner is disabled. To download a file again under Enhanced security after Standard security already released it, choose a new destination filename. Cloud protection and sample submission follow the device's existing policies. On Windows, Enhanced security depends on the configured scanners and their results. The destination filesystem must support origin markings.

Performance presets adjust UFD's own concurrency. The Windows power helper runs only when explicitly invoked through UAC. The current experiment applies a temporary power plan.

### In-app webpage picker

On Windows, choose **Find assets on the page** in the asset picker to open the live website inside UFD. Use **Browse** to scroll or play media and **Select area** to mark items. Choose **Asset list** to confirm the results. Reopening the live picker retains the current page and playback position. UFD uses the system WebView2 Runtime and starts it on demand. The isolated browser profile lives in `UFD Files/Web Preview`.

HTTP attachments triggered from the page appear in **Asset list** for confirmation before the Rust engine downloads them. UFD can identify loaded HLS and DASH manifests by response type, including links without file extensions. A stream is linked to a box on the page only when one manifest can be matched to the player in the current document.

### Browser extension

In Chrome or Edge, enable developer mode on the extension management page and load the portable package's `browser-extension` directory. In UFD, **Settings → Components and connections** opens that directory and lets you copy the local pairing code. Save the code in the extension, then right-click a page, link, image, or video and choose **Download with UFD**. Use **Find assets on this page** to send addressable assets the browser has already loaded to the desktop picker. The pairing code expires when the UFD session ends.

Choose **Select assets on the page** in the extension to drag a box or select items on the original page. Switch between **Browse** and **Select area** to scroll, expand content, and continue selecting. For video, choose **Full video**, **Original audio**, or **Video clip**. **Send to UFD** hands the visible page and selected items to the paired desktop app.

In the desktop **Page preview**, you can refine the selection on the captured view. Selections and video save modes stay synchronized with **Asset list**. Use **Save selected area** to export a PNG of a canvas, text, or other visible content. The preview image is available only for the current session. Browser permissions restrict cross-site embeds, so available URLs depend on what the extension can discover.

## Development and verification

Codex can use the `$ufd` skill to call the same Rust CLI. Copy the [`ufd` skill directory](skills/ufd/SKILL.md) to your Codex skills directory, or extract it from the standalone skill ZIP on GitHub Releases. Point `UFD_CLI` to the extracted `ufd-cli.exe`, or put a source-built `ufd` on your PATH. The skill's `status` command reports the CLI version and data directory. It can download a GitHub Release asset by its exact name and verify a publisher-supplied SHA-256 checksum. Accept the usage policy when prompted for a new data directory.

```text
cargo fmt --check
cargo test --locked --all-features --all-targets
cargo clippy --locked --all-features --all-targets -- -D warnings
cargo check --locked --no-default-features --all-targets
```

On Windows, `tools/package.ps1` produces the portable ZIP, component inventory, and SHA-256 checksums. `tools/benchmark.py` measures performance against a controlled loopback server. `tools/stress_recovery.py` exercises truncated range responses, recovery after process interruption, and multiprocess workloads. `tools/smoke_components.py` can check media and peer-to-peer downloads using local FFmpeg and aria2 binaries. `tools/smoke_transport.py` can check authenticated SFTP and certificate-verified HTTP/3 with a suitable curl build. The transport test uses Paramiko and aioquic to run local servers.

Desktop smoke tests render actual controls in memory with Avalonia Headless and Skia and exercise them with synthetic mouse events. Temporary test data is removed afterward. Test the Windows frame, system UI Automation, and Vulkan drivers on a dedicated Windows desktop using `tools/smoke_desktop.ps1 -VisibleDesktop`.

```powershell
dotnet restore tools/desktop-headless/Ufd.Desktop.Headless.csproj --locked-mode
python tools/smoke_headless.py ./dist/UFD-0.3.4-x86_64-pc-windows-msvc/ufd-cli.exe
```

### Rust SDK and WASM plugins

The Rust SDK entry points are `Store`, `Engine`, `DownloadRequest`, and `ProgressHandler`. Use `Engine::id` to associate UI state with a job before it starts. `Engine::download` and `Engine::resume` accept a `CancellationToken`. `Engine::discover` and `Engine::crawl` list candidate resources before downloading.

Review WASM plugins before use and supply the WASM file, its pinned SHA-256 digest, and the exact allowed domain. Plugins export `memory`, `alloc(i32) -> i32`, and `resolve(i32, i32) -> i64`. The host writes UTF-8 JSON containing `url` and `html`. The plugin returns `Discovery` JSON using an address in the upper 32 bits and a length in the lower 32 bits. It runs in an interpreter with memory and instruction budgets, receives one page from the host, and returns same-origin resources.

### Update verification

Place a trusted Ed25519 public key in `UFD Files/trust/update.pub` as 32 bytes encoded in hexadecimal. The hexadecimal signature covers the original JSON bytes of `UpdateManifest`. `ufd verify-update` checks the signature, target platform, length, hash, and highest known build number. After verification, the user can replace the program manually.

### Validation scope

Windows x64 validation has covered ranged resume, checksum validation across mirrors, WebDAV, FTP, authenticated SFTP, HTTP/3, HLS, DASH, MP3 and MP4 clipping, stream-copy muxing, and BitTorrent downloads from a local web seed. In a rate-limited loopback benchmark using the same 48 MiB file, end-to-end verified delivery took about 10.09 seconds on a single connection, 5.13 seconds in Lite, 2.39 seconds in Balanced, and 1.83 seconds in UltraFast. The times apply to that test setup.

The CI configuration includes Linux and macOS builds. Compatibility across physical devices, additional antivirus products and versions, Windows elevation recovery, and high-bandwidth performance still require dedicated testing.
