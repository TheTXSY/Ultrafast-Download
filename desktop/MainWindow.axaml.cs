using System.Diagnostics;
using System.Net.NetworkInformation;
using System.Text.Json.Nodes;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Interactivity;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Platform.Storage;
using Avalonia.Threading;
using Avalonia.VisualTree;
using static Ufd.Desktop.Design;

namespace Ufd.Desktop;

public partial class MainWindow : Window
{
    private readonly CoreClient core = new();
    private readonly Dictionary<string, JobRow> jobs = [];
    private readonly List<Button> tabs = [];
    private readonly List<TextBlock> tabLabels = [];
    private readonly MatrixTransform lensTransform = new();
    private readonly TranslateTransform pagePosition = new();
    private const double LensBase = 82;
    private double lensX, lensWidth = LensBase, tabWidth = LensBase;
    private static readonly IBrush IslandText = Brush.Parse("#E6F2EE");
    private readonly List<Avalonia.Controls.Shapes.Path> navGlyphs = [];
    private readonly string? dataDir;
    private bool accepted, ready, closing, mayClose, reduceMotion, local, peers;
    private int page = -1, motionGeneration, lookup;
    private string folder = "", root = "", pairToken = "";
    private JsonNode? settings, discovery;
    private string? source;
    private readonly HashSet<int> chosen = [];
    private string category = "all", queueFilter = "all";
    private readonly TextBox link = new() { PlaceholderText = T("粘贴网页、分享链接或文件地址"), Classes = { "composer" } };
    private readonly TextBox batchText = new() { AcceptsReturn = true, Height = 115, PlaceholderText = T("每行粘贴一个链接") };
    private readonly TextBox siteUrl = new() { PlaceholderText = T("站点入口链接") };
    private readonly TextBlock heroStatus = Text(T("准备就绪"), 12, Teal);
    private NetworkDashboard network = new();
    private readonly StackPanel taskList = Stack(6);
    private readonly TextBlock queueCount = Text("", 13, Muted);
    private readonly Button[] queueTabs = new Button[3];
    private Button? inspectButton, selectedButton;
    private Control? dashboard, collectPage;
    private Control? clipPanel;
    private bool resolving, crawling;
    private readonly DispatcherTimer meter = new() { Interval = TimeSpan.FromMilliseconds(240) };
    private int depth = 2, pages = 24;

    public MainWindow() : this(null) { }
    internal MainWindow(string? directory)
    {
        InitializeComponent();
        RefreshMotion();
        Activated += (_, _) => RefreshMotion();
        if (OperatingSystem.IsWindows() && TryGetPlatformHandle()?.HandleDescriptor == "HWND")
            Win32Properties.AddWndProcHookCallback(this, (IntPtr hwnd, uint msg, IntPtr wParam, IntPtr lParam, ref bool handled) =>
            {
                if (msg == 0x001A) // WM_SETTINGCHANGE
                    Dispatcher.UIThread.Post(RefreshMotion);
                return IntPtr.Zero;
            });
        AddHandler(KeyDownEvent, Shortcuts, RoutingStrategies.Tunnel);
        if (OperatingSystem.IsWindows())
            FontFamily = new FontFamily("Microsoft YaHei UI");
        dataDir = directory;
        Lens.RenderTransformOrigin = new RelativePoint(0, .5, RelativeUnit.Relative);
        Lens.RenderTransform = lensTransform;
        PageHost.RenderTransform = pagePosition;
        string[] icons = ["download", "assets", "batch", "settings"];
        for (int i = 0; i < icons.Length; i++)
        {
            int index = i;
            var b = Button("", () => Navigate(index), "nav");
            var name = Text("", 13, Brushes.White, true);
            var glyph = Icon(icons[i], i == 0 ? Ink : Brushes.White, 15);
            b.Content = Row(6, glyph, name);
            b.Width = LensBase;
            navGlyphs.Add((Avalonia.Controls.Shapes.Path)((Canvas)((Viewbox)glyph).Child!).Children[0]);
            tabs.Add(b);
            tabLabels.Add(name);
            NavBar.Children.Add(b);
        }
        SizeChanged += (_, e) => ResizeTabs(e.NewSize.Width);
        Island.IsEnabled = false;
        Island.IsVisible = false;
        foreach (var (icon, act) in new (string, Action)[] {
            ("min",()=>WindowState=WindowState.Minimized),("max",Maximize),("close",Close) })
        {
            var b = Button("", act, "flat");
            b.Content = Icon(icon, Muted, 16);
            b.Width = 37;
            b.Height = 40;
            b.Padding = new Thickness(0);
            WindowControls.Children.Add(b);
            if (icon == "max")
                PropertyChanged += (_, change) =>
                {
                    if (change.Property != WindowStateProperty)
                        return;
                    bool maximized = WindowState == WindowState.Maximized;
                    b.Content = Icon(maximized ? "restore" : "max", Muted, 16);
                    var label = maximized ? T("还原") : T("最大化");
                    ToolTip.SetTip(b, label);
                    Avalonia.Automation.AutomationProperties.SetName(b, label);
                };
        }
        RefreshLanguage();
        Caption.PointerPressed += (_, e) =>
        {
            if (!e.GetCurrentPoint(this).Properties.IsLeftButtonPressed || e.Source is Visual v && v.GetSelfAndVisualAncestors().Any(a => a is Button || a == Island))
                return;
            if (e.ClickCount == 2)
                Maximize();
            else
                BeginMoveDrag(e);
        };
        Dismiss.Click += (_, _) => Notice.IsVisible = false;
        CancelSetup.Click += (_, _) => Do(() => core.Call("cancel-media-install"));
        ShowQueue.Click += (_, _) =>
        {
            queueFilter = "all";
            Navigate(0, false);
            queueTabs[0].BringIntoView();
            queueTabs[0].Focus(NavigationMethod.Tab);
        };
        FolderButton.Click += (_, _) => Do(async () => { if (accepted) Directory.CreateDirectory(folder); await OpenFolder(folder); });
        core.Notification += OnNotification;
        meter.Tick += (_, _) => RefreshMeter();
        Opened += async (_, _) => await Run(InitializeCore);
        NetworkChange.NetworkAddressChanged += NetworkAddressChanged;
        Closing += async (_, e) =>
        {
            if (mayClose)
                return;
            e.Cancel = true;
            if (closing)
                return;
            closing = true;
            NetworkChange.NetworkAddressChanged -= NetworkAddressChanged;
            meter.Stop();
            CloseLivePage();
            try
            {
                await core.Close();
            }
            finally { mayClose = true; Close(); }
        };
    }

    private void NetworkAddressChanged(object? sender, EventArgs args) =>
        Dispatcher.UIThread.Post(() =>
        {
            if (!closing && ready && accepted)
                Do(() => core.Call("network-changed"));
        });

    private void ResizeTabs(double windowWidth)
    {
        double fullWidth = Language == DefaultLanguage ? LensBase : 113;
        bool compact = windowWidth > 0 && windowWidth < Math.Max(640, fullWidth * 4 + 275);
        double width = compact ? 46 : fullWidth;
        if (width == tabWidth)
            return;
        tabWidth = width;
        int inset = compact ? 16 : 32;
        Notice.Margin = new Thickness(inset, 0, inset, 4);
        PageHost.Margin = new Thickness(inset, 10, inset, 24);
        for (int i = 0; i < tabs.Count; i++)
        {
            tabs[i].Width = width;
            tabLabels[i].IsVisible = !compact;
        }
        ++motionGeneration;
        PositionLens(Math.Max(0, page) * width, width);
        PageHost.Opacity = 1;
        pagePosition.Y = 0;
    }

    private void RefreshLanguage()
    {
        string[] labels = [T("下载"), T("素材"), T("采集"), T("设置")];
        for (int i = 0; i < tabs.Count; i++)
        {
            tabLabels[i].Text = labels[i];
            Avalonia.Automation.AutomationProperties.SetName(tabs[i], labels[i]);
            ToolTip.SetTip(tabs[i], $"{labels[i]}  (Alt+{i + 1})");
        }
        string[] windowLabels =
            [T("最小化"), WindowState == WindowState.Maximized ? T("还原") : T("最大化"), T("关闭窗口")];
        for (int i = 0; i < windowLabels.Length; i++)
        {
            ToolTip.SetTip(WindowControls.Children[i], windowLabels[i]);
            Avalonia.Automation.AutomationProperties.SetName(WindowControls.Children[i], windowLabels[i]);
        }
        link.PlaceholderText = T("粘贴网页、分享链接或文件地址");
        batchText.PlaceholderText = T("每行粘贴一个链接");
        siteUrl.PlaceholderText = T("站点入口链接");
        heroStatus.Text = T("准备就绪");
        ShowQueue.Content = T("查看队列");
        CancelSetup.Content = T("取消安装");
        Dismiss.Content = T("关闭");
        ToolTip.SetTip(Dismiss, T("关闭提示 (Esc)"));
        EngineLabel.Text = T("正在连接");
        Mode.Text = T("便携版 {0}", typeof(MainWindow).Assembly.GetName().Version?.ToString(3));
        ResizeTabs(Bounds.Width);
    }

    private async Task InitializeCore()
    {
        core.Start(dataDir);
        var init = await core.Call("init") ?? throw new IOException(T("核心没有返回状态"));
        root = Str(init, "root");
        folder = ShellPath(Str(init, "folder"));
        settings = init["settings"];
        SetLanguage(Str(settings, "interface_language"));
        RefreshLanguage();
        network = new NetworkDashboard();
        mediaSupport = init["mediaSupport"];
        RefreshMotion();
        foreach (var record in (init["jobs"]?.AsArray() ?? []).Reverse())
            if (record != null)
                PutJob(record);
        ready = true;
        accepted = init["accepted"]?.GetValue<bool>() == true;
        ShowStatus();
        if (accepted)
            Navigate(0, false);
        else
            ShowPolicy(Str(init, "policy"), Str(init, "version"));
        if (init["warnings"] is JsonArray w && w.Count > 0)
            Alert(w[0]?.ToString() ?? T("部分任务无法读取"));
    }
    private void ShowPolicy(string policy, string version)
    {
        var lines = policy.Split('\n').Select(s => s.Trim()).Where(s => s.Length > 0 && !s.StartsWith('#')).ToArray();
        var sections = new List<(string Title, string Body)>();
        foreach (var line in lines)
        {
            if (line.StartsWith("**") && line.IndexOf("**", 2, StringComparison.Ordinal) is var end && end > 2)
                sections.Add((T(line[2..end].TrimEnd('。')), T(line[(end + 2)..].Trim())));
        }
        var index = 0;
        var automatic = new CheckBox { Content = AutoSupportLabel, IsChecked = false };
        bool offersComponents = Capability("installable") && !Capability("portable_resolver") &&
            settings?["auto_site_support"]?.GetValue<bool>() != true;
        var sectionTitle = Text("", 20, Ink, true);
        var sectionBody = Text("", 16, Ink);
        var progress = Text("", 13, Teal, true);
        Avalonia.Automation.AutomationProperties.SetLiveSetting(sectionTitle, Avalonia.Automation.AutomationLiveSetting.Polite);
        var bar = new ProgressBar { Minimum = 0, Maximum = sections.Count, Height = 5 };
        var back = Button(T("上一条"), () => { }, "surface");
        var next = Button(T("继续阅读"), () => { }, "primary");
        var agree = BusyButton(T("我同意，开始使用"), T("正在打开…"), async () =>
        {
            if (index != sections.Count - 1)
                return;
            PageHost.IsEnabled = false;
            try
            {
                await core.Call("accept", new { version });
                accepted = true;
                if (automatic.IsVisible && automatic.IsChecked == true)
                    await Save(new { auto_site_support = true });
                ShowStatus();
                Navigate(0, false);
            }
            finally { PageHost.IsEnabled = ready; }
        }, "primary");
        back.Click += (_, _) => Move(index - 1);
        next.Click += (_, _) => Move(index + 1);
        Avalonia.Automation.AutomationProperties.SetAutomationId(next, "ufd-policy-next");
        Avalonia.Automation.AutomationProperties.SetAutomationId(agree, "ufd-policy-accept");
        void Move(int section)
        {
            if ((uint)section >= (uint)sections.Count)
                return;
            index = section;
            var last = index == sections.Count - 1;
            var focusNext = next.IsFocused;
            sectionTitle.Text = sections[index].Title;
            sectionBody.Text = sections[index].Body;
            progress.Text = T("第 {0} / {1} 条", index + 1, sections.Count);
            bar.Value = index + 1;
            back.IsEnabled = index > 0;
            next.IsVisible = !last;
            automatic.IsVisible = last && offersComponents;
            agree.IsVisible = last;
            agree.IsEnabled = last;
            if (last && focusNext)
                agree.Focus(NavigationMethod.Tab);
        }
        var languages = LanguageChooser(Language, async code =>
        {
            PageHost.IsEnabled = false;
            try
            {
                await core.Call("language", new { interface_language = code });
                settings!["interface_language"] = code;
                SetLanguage(code);
                RefreshLanguage();
                network = new NetworkDashboard();
                Notice.IsVisible = false;
                ShowStatus();
                ShowPolicy(policy, version);
            }
            finally { PageHost.IsEnabled = ready; }
        });
        var help = T(lines.FirstOrDefault(line => !line.StartsWith("**")) ?? "");
        PageHost.Content = Stack(16, Header(T("欢迎使用 UFD"), T("使用前，请阅读本机下载与素材处理的使用政策。")),
            Card(languages), Card(Stack(12, Text(T("使用政策 v{0}", version), 19, Ink, true), Text(help, 14, Muted),
                progress, bar, sectionTitle, sectionBody, automatic, Actions(back, next, agree))));
        Scroll.Offset = default;
        Move(0);
    }
    private void Navigate(int next, bool animate = true)
    {
        if (!accepted || !ready)
            return;
        var old = page;
        if (old == next && animate)
            return;
        SetLiveVisible(false);
        page = next;
        Island.IsVisible = true;
        Island.IsEnabled = true;
        if (old == 1 && next != 1)
            ReleaseClip();
        Notice.IsVisible = false;
        Scroll.Offset = default;
        PageHost.Content = next switch
        {
            0 => dashboard ??= BuildDashboard(),
            1 => BuildAssets(),
            2 => collectPage ??= BuildCollect(),
            _ => BuildSettings()
        };
        if (next == 0)
        {
            RefreshQueue();
            RefreshMeter();
        }
        var generation = ++motionGeneration;
        double start = lensX, target = tabWidth * next, startWidth = lensWidth;
        if (!animate || old < 0 || reduceMotion)
        {
            PositionLens(target, tabWidth);
            PageHost.Opacity = 1;
            pagePosition.Y = 0;
            return;
        }
        var clock = Stopwatch.StartNew();
        void Frame(TimeSpan _)
        {
            if (generation != motionGeneration || closing)
                return;
            double t = Math.Clamp(clock.Elapsed.TotalSeconds / .38, 0, 1);
            // An ease-out trajectory, with a travelling leading edge that settles back to a pill.
            double ease = 1 - Math.Pow(1 - t, 4), swell = Math.Sin(Math.PI * t) * Math.Min(18, Math.Abs(target - start) * .14);
            double width = tabWidth + (startWidth - tabWidth) * (1 - ease) + swell;
            PositionLens(Math.Clamp(start + (target - start) * ease - swell * .5, 0, tabs.Count * tabWidth - width), width);
            var enter = 1 - Math.Pow(1 - Math.Min(1, t * 1.38), 3);
            PageHost.Opacity = .62 + .38 * enter;
            pagePosition.Y = 8 * (1 - enter);
            if (t < 1)
                RequestAnimationFrame(Frame);
        }
        Frame(default);
    }
    private void PositionLens(double x, double width)
    {
        lensX = x;
        lensWidth = width;
        lensTransform.Matrix = new Matrix((width - 8) / LensBase, 0, 0, 1, x + 4, 0);
        for (int i = 0; i < tabs.Count; i++)
        {
            var center = (i + .5) * tabWidth;
            var brush = center >= x && center <= x + width ? Ink : IslandText;
            if (tabLabels[i].Foreground == brush)
                continue;
            tabLabels[i].Foreground = brush;
            navGlyphs[i].Stroke = brush;
        }
    }
    private void Maximize() => WindowState = WindowState == WindowState.Maximized ? WindowState.Normal : WindowState.Maximized;
    private Control Header(string title, string subtitle)
    {
        var flow = new FlowLines { HorizontalAlignment = HorizontalAlignment.Right, Width = 310, Opacity = .62 };
        var g = new Grid { MinHeight = 89, ClipToBounds = true };
        g.Children.Add(flow);
        g.Children.Add(Stack(4, Text(title, 32, Ink, true), Text(subtitle, 14, Muted)));
        return g;
    }
    private void ShowStatus()
    {
        EngineLabel.Text = ready ? T("核心已连接") : T("核心已断开");
        FolderButton.IsVisible = accepted && folder.Length > 0;
        FolderButton.Content = T("保存到   ") + Path.GetFileName(Path.TrimEndingDirectorySeparator(folder));
        ToolTip.SetTip(FolderButton, folder);
        string performance = Str(settings, "performance") switch
        {
            "lite" => "Lite",
            "ultra-fast" => "UltraFast",
            _ => "Balanced"
        };
        Mode.Text = performance + "   ·   " + (Str(settings, "security") == "enhanced" ? T("加强安全") : T("默认安全"));
    }
    private void OnNotification(string name, JsonNode? value)
    {
        if (value == null)
            return;
        switch (name)
        {
            case "offline":
                ready = false;
                Island.IsEnabled = false;
                PageHost.IsEnabled = false;
                RefreshMeter();
                ShowStatus();
                Alert(value.ToString());
                break;
            case "job":
            case "progress":
            case "failed":
                PutJob(value);
                break;
            case "job-removed":
                if (jobs.Remove(value.ToString()))
                {
                    RefreshQueue();
                    RefreshMeter();
                }
                break;
            case "media-install":
                UpdateInstallProgress(value);
                break;
            case "quick-download":
                Navigate(0, false);
                link.Text = value.ToString();
                Do(() => Inspect(true, supplied: value.ToString(), enqueue: true));
                break;
            case "link":
                ++lookup;
                link.Text = value.ToString();
                Navigate(0, false);
                break;
            case "discovery":
                ++lookup;
                SetDiscovery(value["page"], Str(value, "url"));
                break;
            case "visual-page":
                ++lookup;
                SetDiscovery(value["page"], Str(value, "url"), value["visual"]);
                break;
            case "snapshot-started":
                Alert(T("正在保存浏览器网页快照…"), false);
                break;
            case "snapshot-complete":
                Alert(T("离线网页已保存 · {0}", Str(value, "index")), false);
                break;
            case "snapshot-error":
                Alert(T("网页快照保存失败 · {0}", value));
                break;
        }
    }
    private void SetDiscovery(JsonNode? result, string? url, JsonNode? visual = null)
    {
        if (result == null)
            return;
        var previous = new Dictionary<(string Url, string Audio), string?>();
        if (visual == null && visualCapture == null && WebAddress(url)?.Equals(WebAddress(source)) == true &&
            discovery?["assets"] is JsonArray oldAssets)
            foreach (int i in chosen.Where(i => (uint)i < (uint)oldAssets.Count))
                previous.TryAdd(MaterialIdentity(oldAssets[i]), visualFormats.GetValueOrDefault(i));
        ReleaseClip();
        discovery = result;
        source = url;
        category = "all";
        chosen.Clear();
        visualFormats.Clear();
        visualCapture = visual;
        visualMode = visual != null;
        if (previous.Count > 0 && result["assets"] is JsonArray assets)
            for (int i = 0; i < assets.Count; i++)
                if (previous.Remove(MaterialIdentity(assets[i]), out var format))
                {
                    chosen.Add(i);
                    if (format != null && (Str(assets[i], "kind") is "video" or "playlist"))
                        visualFormats[i] = format;
                }
        if (visual?["selected"] is JsonArray selected)
            foreach (var index in selected)
                chosen.Add(index!.GetValue<int>());
        if (visual?["formats"] is JsonArray formats)
            foreach (var format in formats)
                visualFormats[format!["index"]!.GetValue<int>()] = Str(format, "kind");
        visibleLimit = 60;
        Navigate(1, page != 1);
    }
    private void ReleaseClip()
    {
        if (clipPanel == null)
            return;
        clipPanel = null;
        clipSlot?.Children.Clear();
        if (clipSlot != null)
            clipSlot.IsVisible = false;
        ResetPreview();
        Do(async () => { await core.Call("release_preview"); });
    }
    private void Alert(string message, bool error = true, bool queue = false)
    {
        if (closing)
            return;
        NoticeText.Text = T(message);
        ShowQueue.IsVisible = queue;
        CancelSetup.IsVisible = false;
        Notice.Background = Brush.Parse(error ? "#F7EAE0" : "#E2EFEB");
        NoticeIcon.Content = Icon(error ? "alert" : "check", error ? Brush.Parse("#895631") : Teal, 18);
        Notice.IsVisible = true;
        Reveal(Notice, -5);
    }
    private void Do(Func<Task> op) => _ = Run(op);
    private async Task Run(Func<Task> op)
    {
        try
        {
            await op();
        }
        catch (Exception e) { Alert(e.Message); }
    }
    private static string Str(JsonNode? node, string key) => node?[key]?.ToString() ?? "";
    private static async Task OpenFolder(string path)
    {
        if (!Directory.Exists(path))
            throw new DirectoryNotFoundException(T("目录不存在"));
        var item = ShellPath(Path.GetFullPath(path));
        var info = OperatingSystem.IsWindows() ? new ProcessStartInfo("explorer.exe") : new ProcessStartInfo(OperatingSystem.IsMacOS() ? "open" : "xdg-open");
        info.UseShellExecute = false;
        info.ArgumentList.Add(item);
        Process.Start(info)?.Dispose();
        await Task.CompletedTask;
    }
    private static string ShellPath(string path)
    {
        if (!OperatingSystem.IsWindows())
            return path;
        if (path.StartsWith(@"\\?\UNC\", StringComparison.OrdinalIgnoreCase))
            return @"\\" + path[8..];
        return path.StartsWith(@"\\?\", StringComparison.Ordinal) ? path[4..] : path;
    }
    private static Uri LocalFileUri(string path) => new(ShellPath(Path.GetFullPath(path)), UriKind.Absolute);
    private async Task<string?> PickFolder() => (await StorageProvider.OpenFolderPickerAsync(new FolderPickerOpenOptions { AllowMultiple = false })).FirstOrDefault()?.TryGetLocalPath();
}
