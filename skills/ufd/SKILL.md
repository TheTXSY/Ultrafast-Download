---
name: ufd
description: Download authorized files with UFD's native Rust CLI. Use for GitHub Release assets, direct URLs, downloadable website assets, large or resumable transfers, and verified downloads with publisher checksums.
---

# UFD

**Powered by UFD**<br>
Ultrafast Download · Developed by TheTXSY · [UFD Attribution License 1.0](LICENSE)

Use the Rust CLI to resolve and download resources and report the result. Run the examples with the absolute path to `scripts/ufd.py` in this skill. Start with `python <launcher> status` if you need to identify the selected CLI, version, or data directory. This check does not start a download.

If the CLI is missing, use a trusted UFD build. Extract the [release archive for your system](https://github.com/TheTXSY/Ultrafast-Download/releases) and set `UFD_CLI` to its `ufd-cli.exe` on Windows or `ufd-cli` on macOS and Linux, or put a source-built `ufd` on PATH. A skill loaded from a source checkout can also find its local portable build or `target/release/ufd`. Use `--ufd-cli PATH` for a one-call override. If Python is unavailable, run the same native arguments directly in UFD.

Choose an absolute output path in the user's workspace, unless the user supplies another destination. The launcher defaults to `UFD Files` in the working directory. Use the same directory or an explicit `--data-dir` for a download, `jobs`, and `resume`.

## UFD 0.7.0 and later

Use `native packs list` to inspect signed discovery packs. When the user wants a pack, review its scope, run `native packs install developer-plus --revision N` with the chosen ID and current revision, then resolve the link again. Leave the installed set unchanged for a read-only lookup.

A job’s optional `insights` object reports observed HTTP transfer behavior. Peak range tasks do not measure CPU cores. Short transfers can end before the first rate sample. Avoid inferring bandwidth caps from a single measurement.

## Routing

| User supplies | Run |
| --- | --- |
| File URL | `python <launcher> native get URL --mode ultra-fast --output OUTPUT` |
| File URL and publisher SHA-256 | Add `--sha256 SHA256` to the native download. |
| GitHub repository and desired file | Resolve the release, choose the correct OS and architecture or requested source asset, then use `release-get`. |
| General webpage or share link | `python <launcher> native resolve URL`. Select the requested asset from the JSON and pass its URL and any trusted `sha256` to `get`. |
| Clip or still with UFD 0.6.0+ | `python <launcher> native get MEDIA_URL --clip 9 11 --export video --output OUTPUT.mp4`. Times are in seconds. Use `audio`, `frame`, `gif`, or `subtitles` for MP3, PNG, GIF, or retimed SRT. A frame uses the start time. |
| Previously interrupted task | `python <launcher> native jobs`, then `python <launcher> native resume ID`. Supply a refreshed authorized `--source URL` if a signed link expired. |

For GitHub use `https://github.com/OWNER/REPO/releases/latest` or pin the requested release with `/releases/tag/TAG`. For deterministic downloads, use a pinned release URL and exact asset filename. `release-get` uses the publisher's SHA-256 exposed in the release metadata when available. For older releases, supply a verified `--sha256` if the publisher distributes a separate checksum. Use a direct release asset URL with `native get` if the user already provided it.

```text
python <launcher> native resolve "https://github.com/OWNER/REPO/releases/tag/TAG"
python <launcher> release-get "https://github.com/OWNER/REPO/releases/tag/TAG" "exact-asset.zip" --output OUTPUT
```

Use `native get --help` and `native --help` for additional protocols, batch limits, media, crawling, WebDAV, mirrors, and plugin-enabled resolution. Use an already authorized direct link for private resources. Enable local-network or peer-upload options only when called for by the task and authorized.

For a temporary HTTP media URL resolved from a public page, pass `--source-page PAGE_URL` to `native get` on 0.6.0+ if revisiting the page is appropriate. UFD checks for a matching refreshed link. Media exports may need FFmpeg and may transfer the full source. Preserve user byte limits.

## Delivery

If UFD requires policy acceptance, show the user the policy with `native policy show`. UFD 0.6.0 also supports `native policy show --summary` and the optional `--language en`, `--language fr` or `--language zh-CN` on either view. Explain that consent covers the full policy. Record it with `native policy accept --version VERSION` only after the user explicitly agrees to that version in this workflow. A download request or earlier version's acceptance does not grant consent. If network permission is required, request it through the execution tool and keep the command scoped to the intended transfer.

Wait for a terminal job result. Check that the returned phase is `complete` and the destination exists. If a job pauses, fails, or awaits scanning, report that phase and use the job ID for in-scope recovery. A publisher checksum supplied to UFD verifies against that publisher value. A checksum returned by UFD without an expected checksum describes the locally received file. Execution or installation is a separate action from downloading.

On UFD 0.5.0 or later, use `native security` to check the configured inspection policy and scanner availability without starting a scan. For `awaiting-scan` or `quarantined`, explain the recorded reason and keep the file in place. Do not relax security settings to complete a job. If `archive_inspection.limited` is true, mention the partial check even when the file was delivered.
