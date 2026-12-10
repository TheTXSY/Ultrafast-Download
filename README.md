# Ultrafast Download

UFD 是一款面向个人和朋友的便携下载与素材工具。它把本地 Rust 下载核心、轻量桌面窗口、命令行和网页资源识别接在一起。项目按 PolyForm Noncommercial 1.0.0 源码公开。

## 运行

首发的 Windows x64 版在 [GitHub Releases](https://github.com/TheTXSY/Ultrafast-Download/releases/latest)。下载 ZIP 后完整解压。

Windows 便携包内运行 `UFD.exe`。首次使用时阅读并确认应用显示的政策。粘贴网页链接并点「识别链接」即可进入「素材选择」。按视频、音频、图片或文件筛选，勾选多项后一起下载。单项的「保存」菜单支持保留原文件、提取音频或裁剪音视频。文件直链也可以点「直接下载」。

```powershell
dotnet restore desktop/Ufd.Desktop.csproj --locked-mode -r win-x64 -p:SelfContained=true
./tools/package.ps1 -Offline
./dist/UFD-0.3.3-x86_64-pc-windows-msvc/UFD.exe
```

桌面前端使用 C#、Avalonia 12 和 .NET 10，界面由原生控件布局、曲线和动画组成。Windows 与 Linux (X11) 优先选择 Vulkan，macOS 优先选择 Metal，均支持软件渲染。可用 `UFD.exe --renderer software` 强制软件渲染，或在 Windows / X11 上用 `--renderer vulkan` 检查独占 Vulkan 路径。设置页可减少动态效果。Windows 便携包自带 .NET 运行文件，构建时需要 .NET 10 SDK。请解压整个 ZIP，保持 UFD 与 ufd-cli、渲染库同目录。

在任一页面按 `Ctrl+L`（macOS 为 `⌘L`）可定位并全选链接，按回车识别。`Alt+1` 至 `Alt+4` 切换下载、素材、采集和设置。点素材名称或行内留白即可勾选，多选提交后点「查看队列」可定位到任务。进度条用深青色显示累计进度，用浅青色标出约一秒内收到的部分，两段都会平滑更新。宽窗口显示近期传输速度曲线，小窗口保留速度和任务数。可在「设置 → 外观与存储」开启「减少动态效果」，Windows 关闭系统动画时也会自动生效。

已知文件大小的下载任务会根据近期速度显示预计剩余时间。RTX 超分辨率则显示编码器报告的进度和预计剩余时间，进入校验或暂停时会清除旧估算。

下载任务完成或暂停后，点任务右侧的「移除」可将它从桌面队列中移除。已下载的文件和断点记录会保留。

素材页的视频行可直接点击「预览」，源文件较小时可以按时间查看画面，较大的视频只读取开头的数据，流媒体只读取开头几个分片。已完成的视频可从下载队列按秒预览，超分任务在原片仍可用时并排显示原片和输出。预览使用「转码与剪辑」组件，已下载的影片直接从本地读取。

下载工作台的网络状况面板显示 UFD 下载总速率、最近 30 秒走势和峰值，以及下载中的任务数。

桌面会话通过子进程的标准输入输出连接 Rust 核心。单机版的构建和运行均无需 Go。关闭窗口会取消正在处理的任务并等待写入。

UltraFast 模式会对支持字节范围的 HTTP 下载从 6 路开始，每次只增加 1 路，最高试探到 64 路。连续两次采样的吞吐提升都不到 1% 时，退回上一档。同源任务共享连接预算，服务端的 `Retry-After` 仍然生效。

命令行和 Rust SDK 与桌面版共享任务状态和文件交付规则。下列 `ufd` 是源码构建的命令名，便携包内的命令行为 `ufd-cli.exe`。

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
# 本机或局域网任务在续传时重新确认网络权限
ufd resume TASK_ID --allow-private
ufd cache --clear
```

程序以可执行文件的位置查找同级 `UFD Files`，也支持 `--data-dir`。默认成品路径为其中的 `Downloads`，可在设置中选其他目录。`staging` 放半成品和待扫描文件，`quarantine` 放隔离文件，`cache` 与前两者独立。默认运行无需安装程序或常驻服务。退出后可整体移动应用及数据目录。

## 当前能力

| 功能 | 本轮实现 |
| --- | --- |
| 普通文件 | Rust HTTP/1.1、HTTP/2、连接复用、可调分块、慢块接手、恢复和 SHA-256 校验。有可信 SHA-256 时，从多个可用来源分配字节范围，主源故障时可从镜像继续。 |
| 其他协议 | WebDAV 列目录及下载，IPFS HTTP 网关，FTP、FTPS、SFTP 和 HTTP/3 使用具备相应特性的 curl。SFTP 校验 `UFD Files/trust/known_hosts`。Rust 内核处理 BitTorrent v1 和 v2 的 `.torrent`、Magnet 及 HTTP(S) Web Seed。v2 混合种子走 v2 数据路径。FTP Web Seed 仍可选用 aria2 的 v1 兼容路径。 |
| 媒体 | 明文 HLS 点播和常见静态单 Period DASH 支持有界预取与分片检查点。已保存且带强 ETag 的连续前缀，在重启时重新核对远端 ETag 和本地字节。原生合并支持兼容 MP4 视频与多种音轨，精确剪辑、转码和预览按需使用 FFmpeg。 |
| 网页与站点 | 同源滚动采集遵守 `robots.txt`，单次最多 2,048 页、深度 10。离线镜像保留静态结构、可用样式、本地链接和附件，目录索引最后交付。 |
| 下载安全 | 文件类型、伪装及 ZIP 风险检查，保留 Windows 来源标记，独立的暂存和隔离目录。Windows 可选 Microsoft Defender 和 ESET 单文件扫描。加强安全要求所有启用的扫描器都完成检查，超时、扫描错误和结果不明确的文件保留在暂存区。 |
| 扩展与分发 | Rust SDK、受限 WASM 站点插件、本机配对的浏览器扩展、Ed25519 更新验证、锁定构建及 SBOM 生成。 |
| 性能和硬件 | Lite、Balanced 和 UltraFast 三档与安全等级独立。普通下载在普通权限运行。Windows 电源助手是可单独启用的实验，带超时和恢复。 |

普通 HTTP 下载、媒体分片和网页采集共享每个内核实例的连接限额，给交互请求留出容量。服务器限制请求时，后续同源请求会读取退避时间。普通 HTTP 下载可重复传入 `--bind-address` 指定本机接口地址，UFD 会探测可用地址，并按连接延迟、吞吐及失败情况调度。省略地址时走系统默认路由。CLI 任务记录中的 `elapsed_ms` 按阶段累计实际运行时间。

离线镜像保存网页的静态 DOM、图片、音视频和附件，原生 `details` 等 HTML 控件可以离线操作。样式中已镜像的图片使用本地路径，其他图片引用会移除，布局规则仍可保留。页面和附件的跳转均受同源与 `robots.txt` 约束。保留可渲染的页面源码有总大小预算，超过预算时保存文本与附件。

浏览器扩展的「保存当前网页供离线浏览」会捕获当前已渲染的 DOM，包括异步加载的内容、开放 Shadow DOM 和当前选择的图片来源。Rust 将内容保存到下载目录中的「网页快照」，并尝试下载页面明确引用的资源和公开 CDN 文件。归档保留静态内容和原生 HTML 控件。网页脚本、依赖服务端的交互、跨源嵌入和需要浏览器登录状态的文件无法在快照中继续运行。扩展使用浏览器已经完成的渲染，便携包无需自带浏览器运行时。

「识别链接」优先用 Rust 查找网页中的媒体标签、结构化数据、播放器配置和 RSS、Atom、JSON Feed 的附件。0.1.11 能直接读取页面内 JW Player、Video.js、Plyr、Hls.js、dash.js、Howler 和 jPlayer 常见写法里的静态媒体地址，也会读取带类型的分享卡片、音视频微数据，并沿页面声明的 oEmbed 和嵌入播放器查找素材。如果页面还没有音视频候选，UFD 会再检查最多两个网页引用的同源播放器脚本，优先读取播放器配置文件。语法解析器随核心编译，无需额外安装 JavaScript 运行时。只在外部脚本运行后才生成的媒体地址仍可能无法识别。B 站投稿可选公开视频或音轨，YouTube 会先检查公开网页直接提供且能读取的格式。可用清晰度取决于站点给匿名访客提供的内容。Google Drive 条目通过 `UFD_GOOGLE_DRIVE_TOKEN` 提供已授权的访问令牌。程序不把带查询参数的源链接写入可恢复任务记录，重新启动后可用 `resume TASK_ID --source URL` 重新输入。

## 可选组件

复制一个链接或一段含单个链接的分享文字，在下载工作台点「粘贴并下载」。文件直链直接加入队列，网页会进入素材选择。输入框已有链接时，按钮显示「直接下载」。桌面端仅在点击粘贴时读取剪贴板。

普通网页解析、常见 H.264 MP4 与 AAC 分轨合并、兼容 MP4 的「提取原声 M4A」均随 Rust 核心提供。封装过程中保留压缩音视频数据，CLI 可用 `ufd get LINK --original-audio` 提取原声。

Windows x64 上，已完成的视频任务可点「RTX 超分」。倍率支持 2×、3×、4×，也可按指定宽高等比缩放，输出最高 4K。RTX 模型和编码画质单独选择。轻量限制处理速度为 24 fps，平衡限制为 60 fps，Boosted 取消软件帧率上限。同一组模型和画质设置在三档使用相同的处理参数。支持 MP4、MOV、MKV 和 WebM 的单视频轨 SDR 内容，输出 HEVC/MKV 并复制音轨。首次可按需安装校验过的 NVEncC 组件（约 59 MiB），本机还需要可用的 FFprobe 和兼容的 NVIDIA RTX 驱动。已有 FFprobe 可直接使用，其他情况可通过内置「转码与剪辑」安装。

「设置 → 高级设置」可保存默认模型、画质、速度和输出尺寸。每条任务可单独调整。

```text
ufd get input.mp4 --nvidia-vsr --nvidia-scale 2 --nvidia-mode boosted
ufd get input.mp4 --nvidia-vsr --nvidia-resolution 2560x1440 --nvidia-model quality4 --nvidia-quality high
```

Windows x64 的「设置 → 组件与连接」提供两个独立选项。「扩展站点支持」下载 yt-dlp 与 QuickJS-NG，合计约 24.3 MiB。素材页遇到缺少可读媒体的 HTTPS 网页时也可直接启用。首次使用可勾选按需获取，遇到缺少兼容组件的 YouTube 播放页或空素材页，会自动获取一次并继续识别。「转码与剪辑」约 35.0 MiB，供 MP3 导出、精确剪辑、预览或原生路径尚未支持的封装使用。两项都从发布方下载，按固定 SHA-256 和本机安全策略检查，保存在 `UFD Files/components`。CLI 使用 `ufd media-support --install --pack resolver` 或 `--pack processing`，`--pack all` 安装两项。

`ufd components` 显示已找到的组件。将自己信任的组件可执行文件置于 `UFD Files/components`，或使用系统已有的可执行文件。FFmpeg 需提供支持常见编解码器的 `ffmpeg` 和 `ffprobe`，试听使用 `ffplay`。curl 的 HTTP/3 和 SFTP 路径取决于该构建的特性。BitTorrent 会直接连接 Tracker 和对等节点，包括对方给出的本地地址，因此需要 `--allow-peer-upload` 和 `--allow-private`。重新启动后续传时需要重新确认会话权限。IPFS 网关可通过 `ufd settings --ipfs-gateway URL` 指定，有可信 SHA-256 时可同时校验。

在「设置 → 传输与安全 → 扫描器与会话权限」可启用本机扫描器，CLI 对应 `ufd settings --defender-scan true` 和 `--eset-scan true`。Defender 使用单文件自定义扫描，遇到服务停用、权限不足或返回不明确的结果时保持待确认。手动勾选扫描器后，默认安全也会逐文件扫描。选用两个扫描器时，两者都要通过。任务记住要求的扫描器，关闭其中一个后会继续待确认。已按默认安全交付的文件，如需按加强安全重新下载，请使用新的目标文件名。扫描器的云保护和样本提交遵循用户已有的设备策略。Windows 加强安全依赖已配置的扫描器及其返回结果，目标文件系统也需要支持来源标记。应用内快速档位仅调整自己的并发。电源助手由用户单独触发，使用 Windows UAC，当前只有临时电源计划这一项实验性改动。

Windows 的「素材选择 → 图形化查找素材」直接打开实时网页。用网页上的「浏览」和「框选」在播放、滚动和选取之间切换，打开下方「素材列表」可逐项确认。返回图形化查找时会继续使用当前网页和播放位置。网页使用系统的 WebView2 Runtime，首次预览时按需启动，独立预览数据位于 `UFD Files/Web Preview`。

网页按钮触发的 HTTP 附件会进入「素材列表」，选择后再由 Rust 内核下载。已经加载的 HLS 和 DASH 清单可按响应类型识别，包含无文件后缀的地址。只有当前文档的播放器和清单一一对应时，才会把动态流关联到画面上的选框。

想在浏览器里直接操作，可在 Chrome 或 Edge 的扩展管理页开启开发人员模式，加载便携包内的 `browser-extension` 文件夹。「设置 → 组件与连接」可以打开这个文件夹并复制本机配对码。把码粘进扩展并保存后，右键网页、链接、图片或视频，选择「用 UFD 下载」。也可以点扩展里的「识别当前网页素材」，把浏览器已加载、带可用地址的素材送到选择页。配对码随 UFD 会话结束而失效。

点扩展里的「在网页上框选素材」可直接在原网页拖框或点选。在「浏览」模式滚动网页或展开内容，再切回「框选」继续选。选中视频后可以选完整视频、原声或截取片段。点「发送到 UFD」会把当前可见画面及选中素材交给配对的本机。桌面「网页预览」可继续框选这张画面，勾选和视频保存方式与「素材列表」同步。框住画布、文字等页面内容也可用「保存框内画面」导出 PNG。预览画面仅供本次会话查看。跨站嵌入播放器受浏览器权限限制，可用地址以实际解析结果为准。

## 开发和验证

Codex 可以用 `$ufd` 技能调用同一套 Rust CLI。把 [skills/ufd](skills/ufd/SKILL.md) 中的 `ufd` 目录复制到 Codex 技能目录，也可以从 Release 下载独立的 Skill ZIP，取出其中的 `ufd` 目录。将 `UFD_CLI` 指向解压后的 `ufd-cli.exe`，或在 PATH 中提供源码构建的 `ufd`。启动器的 `status` 命令可以确认 CLI 版本和数据目录。技能支持按 GitHub Release 的确切文件名下载，使用发布方提供的 SHA-256 校验。首次使用自己的数据目录时，按 UFD 提示确认使用政策。

```text
cargo fmt --check
cargo test --locked --all-features --all-targets
cargo clippy --locked --all-features --all-targets -- -D warnings
cargo check --locked --no-default-features --all-targets
```

Windows 上运行 `tools/package.ps1` 可生成便携 ZIP、组件清单和 SHA-256 校验文件。`tools/benchmark.py` 提供受控回环基准，`tools/stress_recovery.py` 验证范围响应截断、进程中断后重启和多进程工作负载。`tools/smoke_components.py` 可用本机指定的 FFmpeg 和 aria2 检查媒体与对等下载。`tools/smoke_transport.py` 可用具备对应特性的 curl 检查认证 SFTP 和带证书验证的 HTTP/3。该测试使用 Paramiko 和 aioquic 在本机模拟服务器。

日常桌面验收使用 Avalonia Headless 与 Skia 在内存渲染，通过合成鼠标事件测试实际控件。测试完成后清理临时目录。Windows 窗框、系统 UI Automation 和 Vulkan 驱动属于实机验收，在专用桌面使用 `tools/smoke_desktop.ps1 -VisibleDesktop`。

```powershell
dotnet restore tools/desktop-headless/Ufd.Desktop.Headless.csproj --locked-mode
python tools/smoke_headless.py ./dist/UFD-0.3.3-x86_64-pc-windows-msvc/ufd-cli.exe
```

Rust SDK 的入口是 `Store`、`Engine`、`DownloadRequest` 和 `ProgressHandler`。`Engine::id` 可以提前为界面绑定任务状态，`Engine::download`、`Engine::resume` 支持 `CancellationToken`。使用 `Engine::discover` 和 `Engine::crawl` 可以在实际下载之前展示候选资源。

WASM 插件由用户审查后提供 WASM 文件、固定 SHA-256 和精确允许访问的域名。插件导出 `memory`、`alloc(i32) -> i32`、`resolve(i32, i32) -> i64`。宿主写入包含 `url` 和 `html` 的 UTF-8 JSON，结果为 `Discovery` JSON，返回高 32 位地址和低 32 位长度。插件在有内存和指令预算的解释器内运行，从宿主取得一页输入，返回同源资源。

签名验证需要把通过可信渠道取得的 Ed25519 公钥放入 `UFD Files/trust/update.pub`，文件内容为 32 字节公钥的十六进制。签名同样用十六进制，签名覆盖 `UpdateManifest` 的原始 JSON 字节。`ufd verify-update` 验证签名、目标平台、长度、哈希和已知最高构建号，用户可在确认签名后手动替换程序。

Windows x64 本轮验证包含分段续传、多源内容校验、WebDAV、FTP、认证 SFTP、HTTP/3、HLS、DASH、MP3 和 MP4 裁剪、流复制合并及本机 Web Seed 的 BitTorrent 下载。限速回环服务中，同一文件的 48 MiB 端到端校验与交付耗时，单连接约 10.09 秒，Lite 5.13 秒，Balanced 2.39 秒，UltraFast 1.83 秒。数据仅对应这个基准环境。

Linux 和 macOS 构建在 CI 配置中，真实设备兼容性、更多杀软产品与版本、Windows 提权恢复和高带宽性能仍需各自实测。
