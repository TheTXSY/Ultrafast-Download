# Ultrafast Download

By [TheTXSY](https://github.com/TheTXSY) · [UFD Attribution License 1.0](LICENSE)

Paste a file link to download it, or open a webpage inside UFD and draw a box around what you want to save. Pick a video, keep just its audio, or grab the cover images next to it.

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

1. Choose English, Simplified Chinese, or French, then read and accept the usage policy.
2. Paste a link in **Downloads**. For a file link, click **Download directly**. For a webpage, click **Find assets**.
3. Pick the videos, audio, images, or files you want and click **Download selected**.

Downloads go to `UFD Files/Downloads` beside the app on Windows and Linux. On macOS they go to `~/Library/Application Support/UFD/UFD Files/Downloads`.

**File checks** run before delivery. On Windows, UFD gives an isolated inspector read-only access to the file. If isolation fails, the file stays under **Needs review**.

For antivirus scans on Windows, select Microsoft Defender or ESET in **Settings → Transfer and security**. Enhanced security requires a clean result from every selected scanner. Without a supported scanner, files stay under **Needs review**.

## Select assets on the webpage

The integrated live webpage requires Microsoft Edge WebView2 on Windows. On macOS and Linux, use the asset list or the browser extension.

1. In the results, click **Find assets on the page** to open the live webpage inside UFD.
2. Use **Browse** to scroll or play media. Switch to **Select area** and drag a box around a video or a row of cover images. For a video, choose **Full video**, **Original audio**, or **Video clip**.
3. Open **Asset list** to review your picks and download them.

Available assets depend on what the page loads and makes accessible.

## More ways to use UFD

- Pause and resume downloads from the queue. Choose **UltraFast** in Settings to let UFD tune parallel connections.
- Use Chrome or Edge to send links and webpage selections to UFD. Load the bundled `browser-extension` folder and pair it under **Settings → Components and connections**.
- Use `ufd-cli.exe` on Windows or `./ufd-cli` on macOS and Linux for scripts, or download the Codex skill from the release. [Codex skill setup](skills/ufd/SKILL.md)

For supported protocols, CLI examples, and build instructions, see the [technical reference](https://github.com/TheTXSY/Ultrafast-Download/blob/main/docs/technical-reference.md).

## License and credit

The [UFD Attribution License 1.0](LICENSE) allows commercial use, modification and closed-source distribution. Include the license when redistributing UFD code or binaries.

If you distribute UFD or offer a product or hosted service that uses its engine, **credit UFD and TheTXSY prominently**. We recommend these two lines together on your About page, in CLI help or near the top of your library README.

> **Powered by UFD**<br>
> Ultrafast Download · Developed by TheTXSY

For a fork, try “Based on Ultrafast Download (UFD) by TheTXSY.” Equivalent wording and translations are welcome.

Using UFD to download or process a file requires no UFD credit on that file. See the [usage policy](USAGE-POLICY.md) for responsible downloading.
