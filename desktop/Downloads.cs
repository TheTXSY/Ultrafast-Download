using System.Diagnostics;
using System.Net.NetworkInformation;
using System.Text.Json.Nodes;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Input.Platform;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Platform.Storage;
using static Ufd.Desktop.Design;

namespace Ufd.Desktop;

public partial class MainWindow
{
    private Control BuildDashboard()
    {
        var intro = new Grid { MinHeight = 106, ClipToBounds = true };
        var linework = new FlowLines { MaxWidth = 465, Width = 430, HorizontalAlignment = HorizontalAlignment.Right };
        intro.Children.Add(linework);
        var status = Row(7, new Border { Width = 6, Height = 6, Background = Teal, CornerRadius = new CornerRadius(3) }, heroStatus);
        intro.Children.Add(Stack(4, status, Text(T("下载工作台"), 38, Ink, true), Text(T("粘贴链接，选择要保存的视频、音频或文件。"), 14, Muted)));
        var entryIcon = Icon("link", Teal, 24);
        inspectButton = Button(T("识别链接"), () => Do(() => Inspect(false)), "primary");
        inspectButton.Content = Row(9, Text(T("识别链接"), 15, Brushes.White, true), Icon("arrow", Brushes.White, 15));
        Avalonia.Automation.AutomationProperties.SetAutomationId(link, "ufd-link");
        Avalonia.Automation.AutomationProperties.SetName(link, T("资源链接"));
        Avalonia.Automation.AutomationProperties.SetLiveSetting(heroStatus, Avalonia.Automation.AutomationLiveSetting.Polite);
        ToolTip.SetTip(link, OperatingSystem.IsMacOS() ? T("定位链接输入框  ⌘L") : T("定位链接输入框  Ctrl+L"));
        link.KeyDown += (_, e) => { if (e.Key == Key.Enter && !resolving) { e.Handled = true; Do(() => Inspect(false)); } };
        var input = new Border
        {
            CornerRadius = new CornerRadius(16),
            BorderThickness = new Thickness(1),
            BorderBrush = Brush.Parse("#BDD3CB"),
            Background = Brushes.White,
            Padding = new Thickness(15, 7, 7, 7),
            BoxShadow = BoxShadows.Parse("0 3 12 0 #0C244A44"),
            Child = Columns("Auto,*,Auto", entryIcon, link, inspectButton)
        };
        link.GotFocus += (_, _) => { linework.Emphasize(true, reduceMotion); input.BorderBrush = Teal; input.BoxShadow = BoxShadows.Parse("0 0 0 3 #202E8776"); };
        link.LostFocus += (_, _) => { linework.Emphasize(false, reduceMotion); input.BorderBrush = Brush.Parse("#BDD3CB"); input.BoxShadow = BoxShadows.Parse("0 3 12 0 #0C244A44"); };
        var quickDownload = Quick("download", T("粘贴并下载"), () => Do(QuickDownload));
        void UpdateShortcut()
        {
            var label = string.IsNullOrWhiteSpace(link.Text) ? T("粘贴并下载") : T("直接下载");
            if (!resolving)
                heroStatus.Text = string.IsNullOrWhiteSpace(link.Text) ? T("准备就绪") : T("链接已填入");
            ((TextBlock)((StackPanel)quickDownload.Content!).Children[1]).Text = label;
            Avalonia.Automation.AutomationProperties.SetName(quickDownload, label);
        }
        link.TextChanged += (_, _) => UpdateShortcut();
        UpdateShortcut();
        var quick = Columns("*,*,*,*", quickDownload,
            Quick("batch", T("批量链接"), () => Navigate(2)), Quick("torrent", T("种子文件"), () => Do(() => Import(true))),
            Quick("folder", T("本地素材"), () => Do(() => Import(false))));
        quick.RowDefinitions = new RowDefinitions("Auto,Auto");
        var hero = new Border
        {
            Background = new LinearGradientBrush
            {
                StartPoint = new RelativePoint(0, .25, RelativeUnit.Relative),
                EndPoint = new RelativePoint(1, .75, RelativeUnit.Relative),
                GradientStops = [new GradientStop(Color.Parse("#F9FAF4"), 0),
                    new GradientStop(Color.Parse("#EAF4EF"), .54), new GradientStop(Color.Parse("#E0EDF2"), 1)]
            },
            BorderBrush = Brush.Parse("#D6E3DB"),
            BorderThickness = new Thickness(1),
            CornerRadius = new CornerRadius(21),
            Padding = new Thickness(24, 21, 24, 15),
            Child = Stack(12, intro, input, quick)
        };
        var filters = Row(3);
        var choices = new[] { ("all", T("全部")), ("active", T("进行中")), ("held", T("待确认")) };
        for (int i = 0; i < choices.Length; i++)
        {
            var (key, label) = choices[i];
            var b = Button(label, () =>
            {
                if (queueFilter == key)
                    return;
                queueFilter = key;
                RefreshQueue();
                Reveal(taskList, 0);
            }, "choice");
            filters.Children.Add(b);
            queueTabs[i] = b;
        }
        var head = Columns("*,Auto", Row(8, Text(T("任务队列"), 21, Ink, true), queueCount), filters);
        int layout = -1;
        void Reflow(double width)
        {
            bool narrow = width < 640;
            int next = narrow ? 2 : width < 830 ? 1 : 0;
            if (next == layout)
                return;
            layout = next;
            quick.ColumnDefinitions = new ColumnDefinitions(narrow ? "*,*" : "*,*,*,*");
            quick.RowSpacing = narrow ? 6 : 0;
            for (int i = 0; i < quick.Children.Count; i++)
            {
                Grid.SetColumn(quick.Children[i], narrow ? i % 2 : i);
                Grid.SetRow(quick.Children[i], narrow ? i / 2 : 0);
            }
            hero.Padding = narrow ? new Thickness(16) : new Thickness(24, 21, 24, 15);
            linework.Width = next switch { 2 => 100, 1 => 240, _ => 430 };
            linework.Opacity = next switch { 2 => .26, 1 => .45, _ => 1 };
        }
        SizeChanged += (_, e) => Reflow(e.NewSize.Width);
        Reflow(Bounds.Width);
        network.AddEnvironmentButton(BusyButton(T("环境检测"), T("检测中…"), DetectEnvironment, "surface"));
        return Stack(18, hero, network, Stack(12, head, taskList));
    }

    private async Task DetectEnvironment()
    {
        var destination = folder;
        var info = await Task.Run(() =>
        {
            var adapters = NetworkInterface.GetAllNetworkInterfaces()
                .Where(adapter => adapter.OperationalStatus == OperationalStatus.Up &&
                    adapter.NetworkInterfaceType != NetworkInterfaceType.Loopback)
                .Select(adapter => adapter.Name).Distinct().Order().Take(4).ToArray();
            long? disk = null;
            try
            {
                if (Path.GetPathRoot(destination) is { Length: > 0 } path)
                    disk = new DriveInfo(path).AvailableFreeSpace;
            }
            catch (Exception e) when (e is IOException or UnauthorizedAccessException or ArgumentException) { }
            return (adapters, disk);
        });
        var result = await core.Call("download-environment");
        var lines = new List<string>
        {
            info.adapters.Length > 0 ? T("网络接口 · {0}", string.Join(" / ", info.adapters)) : T("没有可用的网络接口"),
            T("逻辑处理器 · {0}", Environment.ProcessorCount),
            T("近期已学习线路 · {0}", result?["learned_routes"]?.GetValue<int>() ?? 0)
        };
        if (info.disk is long bytes)
            lines.Add(T("目标磁盘可用 · {0}", Bytes(bytes)));
        network.ShowEnvironment(string.Join("\n", lines));
    }
    private static Button Quick(string icon, string title, Action action)
    {
        var b = Button(title, action, "quick");
        b.HorizontalAlignment = HorizontalAlignment.Stretch;
        b.HorizontalContentAlignment = HorizontalAlignment.Left;
        b.Padding = new Thickness(9, 8);
        b.Content = Row(8, Icon(icon, Teal, 17), Text(title, 13, Muted));
        return b;
    }
    private readonly SemaphoreSlim inspections = new(1);
    private async Task QuickDownload()
    {
        if (string.IsNullOrWhiteSpace(link.Text))
        {
            var text = Clipboard == null ? null : await Clipboard.TryGetTextAsync();
            if (string.IsNullOrWhiteSpace(text))
            {
                Alert(T("剪贴板里没有链接。"));
                return;
            }
            link.Text = AddressFromShare(text);
        }
        await Inspect(true);
    }
    private static string AddressFromShare(string text)
    {
        var input = text.Trim();
        if (input.Length > 32768)
            throw new IOException(T("分享文字过长，请只粘贴链接。"));
        if (!input.Any(char.IsWhiteSpace) && Uri.TryCreate(input, UriKind.Absolute, out var direct) && !direct.IsFile)
            return input;
        var links = System.Text.RegularExpressions.Regex.Matches(input, @"https?://[^\s<>""“”，。；]+", System.Text.RegularExpressions.RegexOptions.IgnoreCase);
        if (links.Count > 1)
            throw new IOException(T("这段文字中有多个链接，可在「采集 → 批量链接」中分别添加。"));
        return links.Count == 1 ? links[0].Value : input;
    }
    private async Task Inspect(bool direct, bool media = false, string? supplied = null, bool enqueue = false)
    {
        var inputAtStart = link.Text;
        var url = AddressFromShare(supplied ?? inputAtStart ?? "");
        if (!Uri.TryCreate(url, UriKind.Absolute, out var uri) || uri.Scheme == "file")
        {
            Alert(T("请粘贴完整链接。本地文件可以从「本地素材」导入。"));
            link.Focus();
            return;
        }
        if (resolving && !enqueue)
            return;
        await inspections.WaitAsync();
        if (closing)
        {
            inspections.Release();
            return;
        }
        var generation = ++lookup;
        resolving = true;
        heroStatus.Text = T("正在识别资源");
        var original = inspectButton?.Content;
        if (inspectButton != null)
        {
            inspectButton.IsEnabled = false;
            inspectButton.Content = Waiting(T("识别中…"), true);
        }
        Notice.IsVisible = false;
        if (media && page == 1)
            Alert(T("正在查找更多素材…"), false);
        try
        {
            var result = await core.Call("inspect", new
            {
                url,
                local,
                media
            });
            if ((!enqueue && (generation != lookup || (supplied == null && inputAtStart != link.Text))) || result == null)
                return;
            var found = result["page"];
            if (direct && result["file"]?.GetValue<bool>() == true && found?["assets"]?[0] is { } asset)
            {
                await Download(asset);
                if (page == 0)
                    Alert(T("已加入下载队列。"), false, true);
                return;
            }
            if (media && Uri.TryCreate(source, UriKind.Absolute, out var current) && current.Equals(uri)
                && discovery?["assets"] is JsonArray existing && found?["assets"] is JsonArray additional)
            {
                var added = AddDiscoveredMaterials(existing, additional);
                if (page == 1)
                {
                    var message = added > 0 ? T("已补充 {0} 项素材。", added)
                        : existing.Count > 0 ? T("暂无更多素材，可在原网页用 UFD 扩展继续框选。")
                        : T("这次没有拿到可下载素材，可在原网页用 UFD 扩展框选。");
                    Alert(message, false);
                }
                return;
            }
            SetDiscovery(found, url);
            if (!media && !autoSupportAttempted && !installerBusy && !local && uri.Scheme == "https"
                && Capability("installable") && settings?["auto_site_support"]?.GetValue<bool>() == true
                && found?["assets"] is JsonArray assets && !assets.Any(a => Str(a, "kind") is "video" or "audio" or "playlist"))
            {
                bool youtube = uri.Host is "youtu.be" or "youtube.com" || uri.Host.EndsWith(".youtube.com", StringComparison.OrdinalIgnoreCase);
                if ((!Capability("resolver") && (youtube || assets.Count == 0)) || (youtube && !Capability("javascript")))
                {
                    autoSupportAttempted = true;
                    Do(() => InstallMedia("resolver", url));
                }
            }
        }
        catch (Exception e) { if (generation == lookup) Alert(e.Message); }
        finally { resolving = false; heroStatus.Text = string.IsNullOrWhiteSpace(link.Text) ? T("准备就绪") : T("链接已填入"); if (inspectButton != null) { inspectButton.IsEnabled = true; inspectButton.Content = original; } inspections.Release(); }
    }
    private async Task Import(bool torrent)
    {
        var files = await StorageProvider.OpenFilePickerAsync(new FilePickerOpenOptions
        {
            Title = torrent ? T("选择种子文件") : T("导入本地音视频"),
            AllowMultiple = false,
            FileTypeFilter = [new FilePickerFileType(torrent?"BitTorrent":T("音视频")){
                Patterns=torrent?["*.torrent"]:["*.mp4","*.mkv","*.mov","*.webm","*.mp3","*.wav","*.m4a","*.ogg","*.flac"]}]
        });
        if (files.FirstOrDefault()?.TryGetLocalPath() is not { } path)
            return;
        var audio = new[] { ".mp3", ".m4a", ".wav", ".ogg", ".flac" }.Contains(Path.GetExtension(path), StringComparer.OrdinalIgnoreCase);
        var asset = new JsonObject { ["url"] = LocalFileUri(path).AbsoluteUri, ["title"] = Path.GetFileName(path), ["kind"] = torrent ? "file" : audio ? "audio" : "video" };
        if (torrent)
            await Download(asset);
        else
            SetDiscovery(new JsonObject { ["title"] = T("本地素材"), ["assets"] = new JsonArray(asset) }, null);
    }
    private Task<JsonNode?> Download(JsonNode asset, object? action = null) =>
        core.Call("download", new
        {
            asset,
            action = action ?? new
            {
                kind = "original"
            },
            local,
            peers
        });
    private void PutJob(JsonNode n)
    {
        var id = Str(n, "id");
        if (id.Length == 0)
            return;
        bool added = !jobs.TryGetValue(id, out var row);
        if (added)
            jobs[id] = row = new JobRow(id, TaskAction);
        var old = row!.Phase;
        row.Update(n, reduceMotion);
        if (dashboard != null && (added || MatchesQueue(old) != MatchesQueue(row.Phase)))
            RefreshQueue();
        if (page == 0 && added && row.View.Parent == taskList)
            Reveal(row.View, 9);
        else if (page == 0 && old != row.Phase && row.View.Parent == taskList)
            Reveal(row.Badge, 2);
        if (added || old != row.Phase)
            RefreshMeter();
    }
    private async Task TaskAction(JobRow row, string action)
    {
        try
        {
            switch (action)
            {
                case "folder":
                    await OpenFolder(Path.GetDirectoryName(row.File) ?? folder);
                    break;
                case "open":
                    if (row.Phase != "complete" || !JobRow.Openable(row.File) || !File.Exists(row.File))
                        throw new IOException(T("文件无法打开"));
                    Process.Start(new ProcessStartInfo(Path.GetFullPath(row.File)) { UseShellExecute = true, Verb = "open" })?.Dispose();
                    break;
                case "inspect":
                    await Inspect(false, supplied: row.Webpage);
                    break;
                case "nvidia-vsr":
                    await SuperResolve(row);
                    break;
                case "preview-job":
                    await ShowMediaPreview(Path.GetFileName(row.File),
                        seconds => core.Call(action, new { task = row.Id, start = seconds }), "release-job-preview");
                    break;
                case "remove-job":
                    await core.Call(action, new { task = row.Id });
                    Alert(T("已从下载列表移除。"), false, true);
                    break;
                default:
                    await core.Call(action, new { task = row.Id, local, peers });
                    break;
            }
        }
        catch (Exception e) { Alert(e.Message); }
    }
    private bool MatchesQueue(string phase) => queueFilter switch
    {
        "active" => JobRow.IsActive(phase),
        "held" => phase is "awaiting-scan" or "quarantined",
        _ => true
    };
    private Control? emptyQueue;
    private string? emptyFilter;
    private void RefreshQueue()
    {
        if (queueTabs[0] == null)
            return;
        queueCount.Text = jobs.Count.ToString();
        for (int i = 0; i < 3; i++)
        {
            var b = queueTabs[i];
            var s = i == (queueFilter == "active" ? 1 : queueFilter == "held" ? 2 : 0);
            SelectChoice(b, s);
        }
        var shown = jobs.Values.Where(j => MatchesQueue(j.Phase)).OrderByDescending(j => j.Order).ToArray();
        if (shown.Length == 0 && emptyQueue?.Parent == taskList && emptyFilter == queueFilter)
            return;
        if (shown.Length == 0)
        {
            var center = Stack(5, IconWell("tray", "#E4EEEA", 42), Text(queueFilter switch
            {
                "active" => T("当前没有进行中的任务"),
                "held" => T("当前没有待确认的文件"),
                _ => T("还没有下载任务")
            }, 16, Ink, true),
                Text(queueFilter == "all" ? T("识别链接并选好素材后，进度会显示在这里。") : T("切换到「全部」可查看其他任务。"), 13, Muted));
            center.HorizontalAlignment = HorizontalAlignment.Center;
            foreach (var child in center.Children)
                child.HorizontalAlignment = HorizontalAlignment.Center;
            var blank = Card(center, 24);
            blank.MinHeight = 138;
            blank.VerticalAlignment = VerticalAlignment.Stretch;
            taskList.Children.Clear();
            taskList.Children.Add(blank);
            emptyQueue = blank;
            emptyFilter = queueFilter;
            return;
        }
        var visible = shown.Select(j => j.View).ToHashSet();
        for (int i = taskList.Children.Count - 1; i >= 0; i--)
            if (taskList.Children[i] is not Border view || !visible.Contains(view))
                taskList.Children.RemoveAt(i);
        for (int i = 0; i < shown.Length; i++)
            if (shown[i].View.Parent != taskList)
                taskList.Children.Insert(i, shown[i].View);
    }
    private void RefreshMeter()
    {
        bool active = false;
        int downloading = 0;
        double speed = 0;
        foreach (var job in jobs.Values)
        {
            job.ExpireRecent(reduceMotion);
            if (!ready)
                continue;
            active |= job.Active;
            if (job.Phase == "downloading")
            {
                downloading++;
                speed += job.Speed;
            }
        }
        bool history = network.Update(speed, downloading, ready,
            page == 0 && !reduceMotion && WindowState != WindowState.Minimized);
        if (!active && !history)
            meter.Stop();
        else
        {
            var interval = active ? TimeSpan.FromMilliseconds(240) : TimeSpan.FromSeconds(1);
            if (meter.Interval != interval)
                meter.Interval = interval;
            if (!meter.IsEnabled)
                meter.Start();
        }
    }
}

internal sealed class JobRow
{
    public readonly string Id; public readonly Border View;
    public long Order { get; } = Stopwatch.GetTimestamp();
    public string Phase { get; private set; } = ""; public string File { get; private set; } = ""; public string Webpage { get; private set; } = "";
    public static bool IsActive(string phase) => phase is "queued" or "downloading" or "processing" or "verifying" or "scanning";
    public bool Active => IsActive(Phase);
    public double Speed => Phase == "downloading" && Stopwatch.GetElapsedTime(stamp).TotalSeconds < 1.2 ? rate : 0;
    private double rate; private long stamp;
    private readonly TextBlock title = Text("", 15, Ink, true), info = Text("", 12, Muted), state = Text("", 12, Teal), detail = Text("", 12, Muted);
    private readonly Button mainAction, folderAction, upscaleAction, previewAction, removeAction;
    public Border Badge { get; }
    private readonly TransferBar bar = new() { Height = 8 };
    private static readonly IBrush Normal = Brush.Parse("#E4F1EC"), Busy = Brush.Parse("#E5EFF6"),
        Held = Brush.Parse("#F5ECDB"), Error = Brush.Parse("#F6E6E1");
    private string actionKey = "", actionLabel = "";
    private int actionGeneration;
    private double received, total;
    private ulong? remaining;
    private double? processingFraction;
    private bool isUpscaling;
    private readonly TextBlock eta = Text("", 12, Muted);
    public JobRow(string id, Func<JobRow, string, Task> action)
    {
        Id = id;
        title.TextWrapping = TextWrapping.NoWrap;
        title.TextTrimming = TextTrimming.CharacterEllipsis;
        mainAction = Button("", () => { }, "task");
        mainAction.IsVisible = false;
        mainAction.Click += async (_, _) =>
        {
            if (!mainAction.IsEnabled || actionKey.Length == 0)
                return;
            string key = actionKey;
            int request = ++actionGeneration;
            mainAction.IsEnabled = false;
            mainAction.Content = key switch
            {
                "pause" => T("正在暂停…"),
                "resume" => actionLabel == T("重新检查") ? T("正在检查…") : T("正在继续…"),
                "inspect" => T("正在识别…"),
                _ => T("正在打开…")
            };
            try
            {
                await action(this, key);
                // An acknowledgement can arrive before the next progress event.
                await Task.Delay(key is "pause" or "resume" ? 1200 : 160);
            }
            finally
            {
                if (request == actionGeneration)
                {
                    mainAction.Content = actionLabel;
                    mainAction.IsEnabled = true;
                }
            }
        };
        folderAction = Button(T("目录"), () => _ = action(this, "folder"), "task");
        previewAction = Button(T("预览"), () => _ = action(this, "preview-job"), "task");
        previewAction.IsVisible = false;
        removeAction = Button(T("移除"), () => { }, "task");
        Avalonia.Automation.AutomationProperties.SetName(removeAction, T("从列表移除"));
        ToolTip.SetTip(removeAction, T("从列表移除，保留已下载文件"));
        removeAction.Click += async (_, _) =>
        {
            removeAction.IsEnabled = false;
            try { await action(this, "remove-job"); }
            finally { removeAction.IsEnabled = true; }
        };
        upscaleAction = Button(T("RTX 超分"), () => { }, "task");
        upscaleAction.IsVisible = false;
        upscaleAction.Click += async (_, _) =>
        {
            upscaleAction.IsEnabled = false;
            try { await action(this, "nvidia-vsr"); }
            finally { upscaleAction.IsEnabled = true; }
        };
        var heading = Columns("*,Auto", title, Row(5, mainAction, previewAction, upscaleAction, folderAction, removeAction));
        Badge = new Border { CornerRadius = new CornerRadius(10), Padding = new Thickness(9, 2), Child = state };
        eta.IsVisible = false;
        View = Card(Stack(6, heading, bar, Columns("*,Auto", Stack(2, info, eta), Badge), detail), 15);
    }
    public void Update(JsonNode n, bool reduced)
    {
        string previousFile = File, previousWebpage = Webpage;
        if (n["path"] is { } path)
        {
            File = path.ToString();
            title.Text = Path.GetFileName(File);
            ToolTip.SetTip(title, File);
        }
        if (n is JsonObject record && record.ContainsKey("webpage"))
            Webpage = record["webpage"]?.ToString() ?? "";
        if (n["received"] is { } bytes)
            received = bytes.GetValue<double>();
        if (n is JsonObject progress && progress.ContainsKey("total"))
            total = progress["total"]?.GetValue<double>() ?? 0;
        var next = n["phase"]?.ToString() ?? "failed";
        if (next != Phase || previousFile != File || previousWebpage != Webpage)
        {
            Phase = next;
            Badge.Background = Phase switch
            {
                "failed" or "quarantined" => Error,
                "paused" or "awaiting-scan" => Held,
                "downloading" or "processing" or "verifying" or "scanning" => Busy,
                _ => Normal
            };
            (string key, string label) = Phase switch
            {
                _ when Active => ("pause", T("暂停")),
                "complete" when Openable(File) => ("open", T("打开文件")),
                "complete" => ("", ""),
                _ when Webpage.Length > 0 => ("inspect", T("重新识别")),
                "awaiting-scan" => ("resume", T("重新检查")),
                "paused" or "failed" => ("resume", T("继续")),
                _ => ("", "")
            };
            folderAction.IsVisible = Phase == "complete";
            removeAction.IsVisible = !Active;
            upscaleAction.IsVisible = Phase == "complete" && MainWindow.SupportsSuperResolution(File);
            previewAction.IsVisible = Phase == "complete" && new[] { ".mp4", ".mov", ".mkv", ".webm", ".avi", ".m4v", ".ts", ".mpeg", ".mpg" }
                .Contains(Path.GetExtension(File), StringComparer.OrdinalIgnoreCase);
            if (key != actionKey || label != actionLabel)
            {
                ++actionGeneration;
                actionKey = key;
                actionLabel = label;
                mainAction.Content = label;
                mainAction.IsVisible = key.Length > 0;
                mainAction.IsEnabled = true;
                Avalonia.Automation.AutomationProperties.SetName(mainAction, label);
            }
        }
        rate = n["recent_bytes"]?.GetValue<double>() ?? 0;
        stamp = Stopwatch.GetTimestamp();
        remaining = n["remaining_seconds"]?.GetValue<ulong>();
        processingFraction = n["processing_fraction"]?.GetValue<double>();
        string? engineDetail = n["detail"]?.ToString();
        detail.Text = engineDetail == null ? null : T(engineDetail);
        isUpscaling = Phase == "processing" &&
            (processingFraction.HasValue || engineDetail?.StartsWith("正在运行 NVIDIA", StringComparison.Ordinal) == true);
        state.Text = Phase switch
        {
            "queued" => T("等待中"),
            "downloading" => T("下载中"),
            "paused" => T("已暂停"),
            "complete" => T("已完成"),
            "verifying" => T("校验中"),
            "processing" => T("处理媒体"),
            "scanning" => T("检查文件"),
            "awaiting-scan" => T("待确认"),
            "quarantined" => T("已隔离"),
            _ => T("未完成")
        };
        info.Text = isUpscaling
            ? processingFraction is { } fraction ? T("超分辨率  {0:P0}", fraction) : T("正在准备 RTX 超分辨率…")
            : total > 0 ? $"{Bytes(received)}  /  {Bytes(total)}    ·    {Math.Clamp(received / total, 0, 1):P0}" : Bytes(received);
        detail.IsVisible = Phase is "failed" or "quarantined" or "awaiting-scan" && !string.IsNullOrEmpty(detail.Text);
        UpdateBar(Phase == "downloading" ? rate : 0, reduced);
        UpdateEta(0);
    }
    private void UpdateBar(double recentBytes, bool reduced) =>
        bar.Set(Phase == "complete" ? 1 : isUpscaling ? processingFraction ?? 0 : total > 0 ? received / total : 0,
            total > 0 ? recentBytes / total : 0, reduced);

    public void ExpireRecent(bool reduced)
    {
        if (!Active)
            return;
        double age = Stopwatch.GetElapsedTime(stamp).TotalSeconds;
        if (Phase == "downloading" && rate > 0 && age >= 1)
        {
            rate = 0;
            UpdateBar(0, reduced);
        }
        UpdateEta(age);
    }
    private void UpdateEta(double age)
    {
        if (remaining is not { } seconds || age >= 3 || Phase is not ("downloading" or "processing"))
        {
            eta.IsVisible = false;
            return;
        }
        seconds -= Math.Min(seconds, (ulong)age);
        eta.Text = seconds switch
        {
            0 => T("即将完成"),
            < 60 => T("预计剩余 {0} 秒", seconds),
            < 3600 => T("预计剩余 {0} 分 {1} 秒", seconds / 60, seconds % 60),
            < 86400 => T("预计剩余 {0} 小时 {1} 分", seconds / 3600, seconds / 60 % 60),
            _ => T("预计剩余 1 天以上")
        };
        eta.IsVisible = true;
    }
    public void Settle() => bar.Settle();
    public static bool Openable(string file) => new[] { ".mp4", ".mp3", ".wav", ".webm", ".m4a", ".flac", ".mkv", ".mov", ".png", ".jpg", ".jpeg", ".webp", ".pdf" }.Contains(Path.GetExtension(file), StringComparer.OrdinalIgnoreCase);
}

internal sealed class TransferBar : Control
{
    private double current, origin, target, recent, recentOrigin, recentTarget;
    private long start; private bool scheduled;
    private static readonly IBrush Track = Brush.Parse("#E2EBE8"), Settled = Brush.Parse("#286E67"),
        Recent = Brush.Parse("#8ED2C5");
    public void Set(double fraction, double front, bool reduced)
    {
        double next = Math.Clamp(fraction, 0, 1);
        double nextRecent = Math.Clamp(front, 0, next);
        if (reduced || TopLevel.GetTopLevel(this) == null)
        {
            target = next;
            recentTarget = nextRecent;
            Settle();
            return;
        }
        if (target == next && recentTarget == nextRecent)
            return;
        target = next;
        recentTarget = nextRecent;
        origin = current;
        recentOrigin = recent;
        start = Stopwatch.GetTimestamp();
        if (!scheduled)
            Tick(default);
    }
    public void Settle()
    {
        current = origin = target;
        recent = recentOrigin = recentTarget;
        InvalidateVisual();
    }
    private void Tick(TimeSpan _)
    {
        var t = Math.Min(1, Stopwatch.GetElapsedTime(start).TotalSeconds / .20);
        double eased = 1 - Math.Pow(1 - t, 3);
        current = origin + (target - origin) * eased;
        recent = recentOrigin + (recentTarget - recentOrigin) * eased;
        InvalidateVisual();
        scheduled = t < 1 && TopLevel.GetTopLevel(this) != null;
        if (scheduled)
            TopLevel.GetTopLevel(this)?.RequestAnimationFrame(Tick);
    }
    public override void Render(DrawingContext c)
    {
        var rect = new Rect(Bounds.Size);
        double radius = rect.Height / 2;
        c.DrawRectangle(Track, null, rect, radius, radius);
        if (current <= 0)
            return;
        var r = rect.WithWidth(rect.Width * current);
        c.DrawRectangle(Settled, null, r, radius, radius);
        if (recent > 0)
        {
            var w = Math.Min(recent, current) * rect.Width;
            using var clip = c.PushClip(new RoundedRect(r, radius));
            c.FillRectangle(Recent, new Rect(r.Right - w, 0, w, rect.Height));
        }
    }
}
