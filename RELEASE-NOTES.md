# UFD 0.7.0 · Beyond Links

- Add six optional [discovery packs](Plugins/README.md) to the signed catalog with offline copies and CLI support.
- Look for missing player sources even when background audio is present. Refresh a page explicitly to bypass the five-minute cache.
- Apply enabled rules inside embedded players. Read alternate sources, captions, structured media lists, podcast transcripts, Atom attachments and oEmbed photos. Keep subtitles associated with the right frame.
- Recognize common GitHub view links, Internet Archive download directories, and both modern and legacy arXiv identifiers.
- Select linked captions and posters or other visible images in a gallery from the selection overlay.
- Number collection items, preserve supported repository paths, review model shards and skip verified duplicates. Existing files of uncertain identity stay untouched.
- Open transfer details to see range activity and measured throughput. Optional cross-session route hints expire after 30 minutes. Turn the setting off to clear saved hints.

## UFD 0.6.2

- **Plugins** now separates web filters, website rules, languages and application updates.
- **Website patches** add support for galleries, custom players and documents. Install or disable them without rebuilding UFD.
- **Language packs** add Traditional Chinese converted from Simplified Chinese and partial Spanish, German and Japanese interfaces. Restart after selecting a pack. The original policy texts remain unchanged.
- **Component updates** verify a signed file inventory, reuse matching files and build a separate portable copy. No background updater runs.
- **Concurrent settings** retain the slower-write fix from the refreshed 0.6.1 release.

## UFD 0.6.1 · Safe Passage

- On Windows, open a page directly in **Web view**. Choose a private, session-only or remembered profile and sign in on the site.
- **Live assets** prioritizes newly updated links, including on long pages. Search by name or website, keep your picks as the page changes, then review them in the asset list.
- **HyperShield Web** adds tracking controls, site data management and optional request filtering.
- **Plugins** checks compatibility and installs signed AdBlock and Metrics host lists through the UltraFast core. Disable, update or remove them at any time.

Browser sign-in does not grant the download engine access to restricted media. Web view requires WebView2 on Windows. On macOS and Linux, use the browser extension or the asset list.

## UFD 0.6.0 · In Focus

Clip a video, crop a picture, or take a passage from a document. Collect selections in the basket and save them together.

- **In Focus** adds a zoomable filmstrip, waveform, loop preview, frame stepping, caption search, and multiple selections. Export MP4 video, MP3 audio, a PNG still, a GIF, or retimed SRT subtitles.
- **Images and documents** open from the asset list, local imports and completed downloads. Crop pictures, static SVG shapes, font specimens and, on Windows, PDF pages. Search and extract plain text or select embedded images in supported Office documents, OpenDocument files, EPUB, CBZ and ZIP.
- **Design files and web formats** include embedded images in Krita, OpenRaster, Sketch and KMZ files. Windows can unpack WOFF and WOFF2 fonts in memory. AVIF and HEIC can fall back to an existing FFmpeg installation when the system decoder is unavailable.
- **Component setup** shows download speed, elapsed time, extraction progress and file checks while you use other pages.
- **Usage policy v4** opens with five key points. Read or copy the full text in English, French or Simplified Chinese, jump to regional terms, or revisit it in Settings. Previous versions require fresh acceptance before downloads resume.
- **Basket** keeps selections from different pages together until you quit. Name files, choose subfolders, and queue the items you want.
- **Asset discovery** groups related media, covers, captions, and files. Search the results or locate an item on the live page. Selecting one video clip in the Windows picker opens the editor directly.
- **Transfers** adjust concurrency one request at a time. A stalled range can give up unfinished work. After a temporary disconnect, UFD can retry and look for a matching refreshed link on the source page.
- **Selective fetching** uses compatible MP4 indexes and timed HLS or DASH segments where possible. Some clips still require the full input. Integrity checks and the selected HyperShield policy apply before delivery.

The live in-app webpage uses WebView2 on Windows. Audio and video previews and encoding use optional FFmpeg tools. The picture and document editor accepts sources up to 32 MiB. PDF pages are rendered as images. Office text extraction does not reproduce the original layout. Access restrictions and unsupported formats can limit what the editor offers.
