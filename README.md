# Ultrafast Download

By [TheTXSY](https://github.com/TheTXSY) · [UFD Attribution License 1.0](LICENSE)

Paste a link and choose what to save. Download a file, grab the cover art, or pick just the part of a video you need for a presentation.

**[Download UFD for Windows, macOS or Linux](https://github.com/TheTXSY/Ultrafast-Download/releases/latest)**

Choose the archive for your machine, extract it, then start UFD.

| Platform | Filename ends in | Launch |
| --- | --- | --- |
| Windows x64 | `x86_64-pc-windows-msvc.zip` | Open `UFD.exe` |
| Mac with Apple silicon | `aarch64-apple-darwin.zip` | Open `UFD.app` |
| Intel Mac | `x86_64-apple-darwin.zip` | Open `UFD.app` |
| Linux x64 | `x86_64-unknown-linux-gnu.tar.gz` | Run `./UFD` |
| Linux ARM64 | `aarch64-unknown-linux-gnu.tar.gz` | Run `./UFD` |

The Mac app is ad-hoc signed, without Apple Developer ID signing or notarization. macOS may block it on first launch. Linux builds target glibc desktops with X11 or XWayland.

## Start here

1. Choose English, Simplified Chinese or French. Review the five key points or open **Full terms**. Continue only if you agree to the complete policy.
2. Paste a link in **Downloads**. For a file link, click **Download directly**. For a webpage, click **Find assets**.
3. Pick the videos, audio, images, or files you want and click **Download selected**.

Downloads go to `UFD Files/Downloads` beside the app on Windows and Linux. On macOS they go to `~/Library/Application Support/UFD/UFD Files/Downloads`.

**File checks** run before delivery. On Windows, UFD gives an isolated inspector read-only access to the file. If isolation fails, the file stays under **Needs review**.

For antivirus scans on Windows, select Microsoft Defender or ESET in **Settings → Transfer and security**. Enhanced security requires a clean result from every selected scanner. Without a supported scanner, files stay under **Needs review**.

## Select assets on the webpage

The integrated live webpage requires Microsoft Edge WebView2 on Windows. On macOS and Linux, use the asset list or the browser extension.

1. Paste a link and choose **Web view** on Windows, or click **Find assets on the page** in the results. Open **Live assets** to see new items and search by name or website without losing your picks.
2. Use **Browse** to scroll or play media. Switch to **Select area** and drag a box around a video or a row of cover images. For a video, choose **Full video**, **Original audio**, or **Video clip**.
3. Open **Asset list**. A single **Video clip** opens the editor. For other selections, review the list and choose **Download selected**.

**Need to sign in?** Check the address, choose **Private**, **This session** or **Stay signed in**, then sign in on the website. Switching profiles opens the site’s home page. UFD keeps the browser’s sign-in separate from the downloader. Some sites restrict embedded sign-in or require cookies for downloads.

**Want to filter ads or analytics?** Open **Plugins** in the top bar and install a [signed rule pack](https://github.com/TheTXSY/Ultrafast-Download/tree/main/Plugins). Click the shield in Web view to tune or pause filtering for a site. You can disable or uninstall packs from **Plugins**.

The picker can only offer assets the page makes accessible. Use **Show on page** in a result’s menu to find it again.

## Flow in UFD 0.8.0

- **Watch a scene while the file downloads.** Use Preview on a supported MP4 download and drag the In Focus timeline. UFD prioritizes the part you want and keeps it for the full download. Preview needs the optional media tools.
- **Pick the right asset.** Draw a box with Smart selection on. Switch to All to include tiny icons. On Windows, use Export in the embedded page to save boxed text as TXT or a text-only PDF.
- **Need one file inside a ZIP?** In Assets, choose **Browse remote ZIP**. If the server and archive support it, search the directory and download just that file.
- **Continue tomorrow.** Save selected basket items in **Workspace**. Use public, permanent HTTPS links. Snapshots are plain local files, and links containing query parameters are skipped.
- **Keep an eye on the queue.** Open **Batch actions → Mini window**. Turn on **Ink teal dark mode** in Settings.

## More ways to use UFD

**Looking for one file?** Press **Ctrl+F** (**⌘F** on Mac) in Downloads to search the queue by file name. In Assets, use the same shortcut to find a name, format or source. Press **Esc** to clear your search.

**Several versions of one video?** Look for the player heading. Pick a quality and use **Select companion files** to check its linked captions, cover or audio. Switch to **Thumbnail view** to see available posters and images. Use Shift to select a range or use the arrow keys and Space.

**Only part of a batch worked?** Check the reason beside each item. Use **Retry failed items** in the asset list or basket. For transfers that have already started, open **Batch actions** in the queue.

**Reviewing a long list?** Choose **Selected** to see just the items you checked. If a link expires, refresh the assets on the same page. UFD keeps selections it can match and tells you how many need another look.

**Missing a file?** Open **Plugins → Discovery**, install a matching pack and search again. Try Developer+ for a GitHub folder, Academic+ for a paper, or Gallery+ for originals. Media+, Cloud+ and Archive+ cover player data, file shares and public archives. All six starter packs install offline.

**Saving a collection?** Choose **Collection** in the asset list, or open the selection menu in a compact window. Name the folder and select the items to keep. UFD preserves supported repository folders and flags missing numbered model shards. Leave numbering off for models. Public HTTPS collections without query parameters can be checked every 15 minutes while you keep the asset view open. New items are reported for review. Existing files are skipped only on a SHA-256 match.

**Curious about speed?** Expand **Transfer details** in a queue row. Optional route memory under **Settings → Transfer and security** can help later UltraFast jobs probe a known source. It is off by default.

## Other packs

Open **Plugins** and choose a category. Small site and language packs are included for offline installation.

- **Websites** adds rules for original photos, custom audio and video players, lecture notes and captions. Install a pack, then search again or reload the page.
- **Languages** adds Traditional Chinese and starter translations for Spanish, Japanese and German. Choose **Use language**, then restart. Missing strings fall back to Simplified Chinese or English.
- **App updates** checks a separate signed manifest. Review how many files will change or open an offline manifest. UFD copies unchanged program files locally and fetches only changed files. Open the new portable folder when it is ready. Keep the previous copy to switch back. Profiles and download history stay in their original location.

The web filters remain optional and only apply to the integrated Windows browser. See [pack formats](Plugins/README.md) and [component updates](Updates/README.md).

## Save just the part you need with In Focus

1. Click **In Focus** beside a video or audio track. Scroll over the timeline to zoom at the pointer. Hold **Shift** and scroll to pan. Drag the two handles, or open **Captions** and pick a line to set the time range.
2. Click **+** for another range. Choose MP4, MP3, PNG, GIF, or SRT and click **Save clip**. Each range produces a separate file.
3. To collect files from several pages first, choose **Add to basket**. In **Basket**, give them names and subfolders, then click **Download selected**. The basket clears when you quit.

You can also open **In Focus** beside a picture, document or archive. Try **Import local files** for files already on your computer.

- **Crop a picture.** Drag a box, use the arrow keys for fine adjustments, then choose **Save selection** for a PNG. On Windows you can crop a PDF page the same way.
- **Take a passage.** Open a Word document, presentation, spreadsheet or ebook. Pick a section or embedded picture. Search the current page, highlight text and save it as a TXT file.
- **Browse a ZIP or CBZ.** Pick an image or text file from the list. You can also crop embedded images in Krita, OpenRaster and Sketch files, or preview a font without installing it.

Common pictures and documents work directly. AVIF and HEIC can use FFmpeg if the system cannot decode them.

Audio and video editing uses optional FFmpeg tools. On Windows x64, enable **Transcoding and clips** in **Settings → Components and connections**. The status bar below the navigation shows download, extraction and file checks. On macOS or Linux, put `ffmpeg`, `ffprobe` and, for listening, `ffplay` on your PATH. Timed text files such as SRT and WebVTT work directly.

## More ways to use UFD

- Pause and resume downloads from the queue. UFD adjusts parallel requests as your connection changes. Choose **UltraFast** in Settings for the highest concurrency limit.
- Use Chrome or Edge to send links and webpage selections to UFD. Load the bundled `browser-extension` folder and pair it under **Settings → Components and connections**.
- Use `ufd-cli.exe` on Windows or `./ufd-cli` on macOS and Linux for scripts, or download the Codex skill from the release. [Codex skill setup](https://github.com/TheTXSY/Ultrafast-Download/blob/main/skills/ufd/SKILL.md)

For supported protocols, CLI examples, and build instructions, see the [technical reference](https://github.com/TheTXSY/Ultrafast-Download/blob/main/docs/technical-reference.md).

## License and credit

The [UFD Attribution License 1.0](LICENSE) allows commercial use, modification and closed-source distribution. Include the license when redistributing UFD code or binaries.

If you distribute UFD or offer a product or hosted service that uses its engine, **credit UFD and TheTXSY prominently**. We recommend these two lines together on your About page, in CLI help or near the top of your library README.

> **Powered by UFD**<br>
> Ultrafast Download · Developed by TheTXSY

For a fork, try “Based on Ultrafast Download (UFD) by TheTXSY.” Equivalent wording and translations are welcome.

Using UFD to download or process a file requires no UFD credit on that file. Check that you have the rights to use and share the content itself.

Review the usage policy in **Settings → Usage policy** or read it here in [English](USAGE-POLICY.en.md), [简体中文](USAGE-POLICY.md) or [Français](USAGE-POLICY.fr.md).
