using System.Diagnostics;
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
    internal MotionTimeline Motion { get; }
    private readonly CoreClient core = new();
    private readonly Dictionary<string, JobRow> jobs = [];
    private readonly List<Button> tabs = [];
    private readonly List<(TextBlock Light, TextBlock Dark)> tabLabels = [];
    private readonly TranslateTransform lensTransform = new();
    private readonly TranslateTransform pagePosition = new();
    private const double LensBase = 96;
    private double lensX, lensWidth = LensBase, tabWidth = LensBase, lensVelocity;
    private static readonly IBrush IslandText = Brush.Parse("#E6F2EE");
    private readonly string? dataDir;
    private bool accepted, ready, closing, mayClose, reduceMotion, local, peers;
    private int page = -1, lookup;
    private string folder = "", root = "", pairToken = "";
    private JsonNode? settings, discovery, scannerSupport;
    private string? source;
    private readonly HashSet<int> chosen = [];
    private string category = "all", queueFilter = "all";
    private readonly TextBox link = new() { PlaceholderText = T("粘贴网页、分享链接或文件地址"), Classes = { "composer" } };
    private readonly TextBox batchText = new() { AcceptsReturn = true, Height = 192, PlaceholderText = T("每行粘贴一个链接") };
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
        Motion = new MotionTimeline(this);
        InitializeComponent();
        TextOptions.SetTextRenderingMode(this, TextRenderingMode.Antialias);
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
        dataDir = directory;
        Lens.RenderTransform = lensTransform;
        FolderIcon.Content = Icon("folder", Teal, 16);
        PageHost.RenderTransform = pagePosition;
        string[] icons = ["download", "assets", "batch", "settings"];
        for (int i = 0; i < icons.Length; i++)
        {
            int index = i;
            var b = Button("", () => Navigate(index), "nav");
            var light = NavigationLabel(icons[i], IslandText, out var name);
            var dark = NavigationLabel(icons[i], Ink, out var inkName);
            Avalonia.Automation.AutomationProperties.SetAccessibilityView(inkName, Avalonia.Automation.AccessibilityView.Raw);
            b.Content = light;
            b.Width = LensBase;
            tabs.Add(b);
            tabLabels.Add((name, inkName));
            NavBar.Children.Add(b);
            // Match the nav template's content presenter. Padding on a Border
            // rounds differently from the presenter's margin at fractional DPI.
            NavInk.Children.Add(new Border
            {
                Width = LensBase,
                Child = new Avalonia.Controls.Presenters.ContentPresenter
                {
                    Margin = new Thickness(6), Content = dark,
                    HorizontalContentAlignment = HorizontalAlignment.Center,
                    VerticalContentAlignment = VerticalAlignment.Center
                }
            });
        }
        SizeChanged += (_, e) => ResizeTabs(e.NewSize.Width);
        ScalingChanged += (_, _) => ResizeTabs(Bounds.Width);
        Island.IsEnabled = false;
        Island.IsVisible = false;
        foreach (var (icon, act) in new (string, Action)[] {
            ("min",()=>WindowState=WindowState.Minimized),("max",Maximize),("close",Close) })
        {
            var b = Button("", act, "flat");
            b.Content = Icon(icon, Muted, 18);
            b.Classes.Set("close", icon == "close");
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
                    b.Content = Icon(maximized ? "restore" : "max", Muted, 18);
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
        Dismiss.Click += (_, _) => DismissNotice();
        CancelSetup.Click += (_, _) => Do(() => core.Call("cancel-media-install"));
        ShowQueue.Click += (_, _) =>
        {
            queueFilter = "all";
            Navigate(0, false);
            queueTabs[0].Focus(NavigationMethod.Tab);
            Dispatcher.UIThread.Post(() =>
            {
                if (page == 0 && !closing && taskList.Children.Count > 0)
                    taskList.Children[0].BringIntoView();
            }, DispatcherPriority.Loaded);
        };
        FolderButton.Click += (_, _) => Do(async () => { if (accepted) Directory.CreateDirectory(folder); await OpenFolder(folder); });
        core.Notification += OnNotification;
        meter.Tick += (_, _) => RefreshMeter();
        Opened += async (_, _) => await Run(InitializeCore);
        Closing += async (_, e) =>
        {
            if (mayClose)
                return;
            e.Cancel = true;
            if (closing)
                return;
            closing = true;
            Motion.SetReduced(true);
            meter.Stop();
            CloseLivePage();
            try
            {
                await core.Close();
            }
            finally { mayClose = true; Close(); }
        };
    }

    private static StackPanel NavigationLabel(string icon, IBrush ink, out TextBlock name)
    {
        name = Text("", 14, ink);
        name.FontWeight = FontWeight.Medium;
        var label = Row(7, Icon(icon, ink, 18), name);
        label.HorizontalAlignment = HorizontalAlignment.Center;
        return label;
    }

    private double ExtraSpace => Bounds.Width < 850 ? 0 : Math.Clamp(Math.Round((Bounds.Height - 770) / 14), 0, 12);
    private bool CompactHeight => Bounds.Height is > 0 and < 600;

    // Pages can be rebuilt on each visit. Only the attached page should
    // observe window changes, including rotations and monitor switches.
    private void FitHeight(Control view, Action<bool> layout)
    {
        bool? previous = null;
        void Update()
        {
            if (previous == CompactHeight)
                return;
            previous = CompactHeight;
            layout(CompactHeight);
        }
        void Resized(object? sender, SizeChangedEventArgs args) => Update();
        view.AttachedToVisualTree += (_, _) => { Update(); SizeChanged += Resized; };
        view.DetachedFromVisualTree += (_, _) => SizeChanged -= Resized;
    }

    private void ResizeTabs(double windowWidth)
    {
        double fullWidth = Language == DefaultLanguage ? LensBase : 124;
        double room = Math.Floor((windowWidth - 288) / 4);
        bool compact = windowWidth > 0 && room < (Language == DefaultLanguage ? 74 : 120);
        double width = compact ? 48 : windowWidth == 0 ? fullWidth : Math.Min(fullWidth, room);
        // Match the rounded width of each button before accumulating four offsets.
        width = Math.Round(width * RenderScaling) / RenderScaling;
        Wordmark.IsVisible = windowWidth == 0 || windowWidth >= 520;
        bool shortWindow = Bounds.Height is > 0 and < 735;
        bool small = windowWidth is > 0 and < 810;
        double extra = ExtraSpace;
        int inset = small ? 16 : windowWidth < 1040 ? 24 : 32;
        Caption.Height = shortWindow ? 64 : small ? 68 : 76 + extra;
        Footer.Height = shortWindow ? 40 : 44;
        Caption.Margin = new Thickness(inset, 0);
        Footer.Padding = new Thickness(inset, 0);
        SelectionTray.Margin = new Thickness(inset, CompactHeight ? 6 : 8);
        LiveHost.Margin = new Thickness(inset, 2, inset, 12);
        Notice.Margin = new Thickness(inset, 0, inset, 6);
        PageHost.Margin = new Thickness(inset, 6 + extra, inset, shortWindow ? 6 : small ? 12 : 18);
        batchText.Height = CompactHeight ? Math.Clamp(Bounds.Height - 300, 120, 180)
            : Math.Clamp(Bounds.Height - (windowWidth - 2 * inset >= 900 ? 460 : 520), 136, 360);
        UpdateFolderLabel(windowWidth);
        if (width == tabWidth)
            return;
        tabWidth = width;
        for (int i = 0; i < tabs.Count; i++)
        {
            NavInk.Children[i].Width = tabs[i].Width = width;
            var (light, dark) = tabLabels[i];
            ((StackPanel)light.Parent!).Spacing = ((StackPanel)dark.Parent!).Spacing = compact ? 0 : 7;
            light.IsVisible = dark.IsVisible = !compact;
        }
        Motion.Cancel(Lens);
        PositionLens(Math.Max(0, page) * width, width);
        PageHost.Opacity = 1;
        pagePosition.X = pagePosition.Y = 0;
    }

    private void RefreshLanguage()
    {
        FontFamily = Language == DefaultLanguage
            ? new FontFamily("Noto Sans SC, PingFang SC, Noto Sans CJK SC, Microsoft YaHei UI, Segoe UI, sans-serif")
            : new FontFamily("Segoe UI Variable Text, Segoe UI, Noto Sans SC, PingFang SC, Noto Sans CJK SC, Microsoft YaHei UI, sans-serif");
        string[] labels = [T("下载"), T("素材"), T("采集"), T("设置")];
        for (int i = 0; i < tabs.Count; i++)
        {
            tabLabels[i].Light.Text = tabLabels[i].Dark.Text = labels[i];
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
        SetGlyph(Dismiss, "close", T("关闭"));
        ToolTip.SetTip(Dismiss, T("关闭提示 (Esc)"));
        EngineLabel.Text = T("正在连接");
        Mode.Text = T("便携版 {0}", typeof(MainWindow).Assembly.GetName().Version?.ToString(3)) + "  ·  Beyond Safety";
        ResizeTabs(Bounds.Width);
    }

    private async Task InitializeCore()
    {
        core.Start(dataDir);
        var init = await core.Call("init") ?? throw new IOException(T("核心没有返回状态"));
        root = Str(init, "root");
        folder = ShellPath(Str(init, "folder"));
        settings = init["settings"];
        scannerSupport = init["scannerSupport"];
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
        var sections = Stack(15, SectionTitle(T("使用政策 v{0}", version), "shield"));
        int number = 0;
        foreach (var line in policy.Split('\n').Select(s => s.Trim()).Where(s => s.Length > 0 && !s.StartsWith('#')))
        {
            if (line.StartsWith("**") && line.IndexOf("**", 2, StringComparison.Ordinal) is var end && end > 2)
            {
                var index = Text((++number).ToString("00"), 14, Teal, true);
                index.VerticalAlignment = VerticalAlignment.Top;
                index.Margin = new Thickness(0, 1, 0, 0);
                var body = Text(T(line[(end + 2)..].Trim()), 14, Muted);
                body.LineHeight = 22;
                sections.Children.Add(Columns("Auto,*", index, Stack(3, Text(T(line[2..end].TrimEnd('。')), 15, Ink, true), body)));
            }
            else
            {
                var paragraph = Text(T(line), 15);
                paragraph.LineHeight = 24;
                sections.Children.Add(paragraph);
            }
        }
        var automatic = new CheckBox
        {
            Content = Text(AutoSupportLabel, 14, Muted), IsChecked = false, Classes = { "surface" },
            IsVisible = Capability("installable") && !Capability("portable_resolver")
        };
        Avalonia.Automation.AutomationProperties.SetName(automatic, AutoSupportLabel);
        var agree = BusyButton(T("我同意，开始使用"), T("正在打开…"), async () =>
        {
            PageHost.IsEnabled = false;
            try
            {
                await core.Call("accept", new { version });
                accepted = true;
                if (automatic.IsVisible && (automatic.IsChecked == true) != (settings?["auto_site_support"]?.GetValue<bool>() == true))
                    await Save(new { auto_site_support = automatic.IsChecked == true });
                ShowStatus();
                Navigate(0, false);
            }
            finally { PageHost.IsEnabled = ready; }
        }, "primary");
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
                SetNotice(false, animate: false);
                ShowStatus();
                ShowPolicy(policy, version);
            }
            finally { PageHost.IsEnabled = ready; }
        });
        agree.HorizontalAlignment = HorizontalAlignment.Right;
        var policyView = Stack(16, Header(T("欢迎使用 UFD"), T("使用前，请阅读本机下载与素材处理的使用政策。")),
            Card(Stack(19, languages, Divider(), sections, Divider(), automatic, agree), 24));
        policyView.MaxWidth = 900;
        Scroll.Offset = default;
        PageHost.Content = policyView;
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
        {
            ReleaseClip();
            ClearAssetView();
        }
        SetNotice(false, animate: false);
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
        bool interrupted = Motion.IsMoving(Lens);
        Motion.Cancel(Lens);
        double left = lensX, right = lensX + lensWidth, target = tabWidth * next;
        if (!animate || old < 0 || reduceMotion)
        {
            PositionLens(target, tabWidth);
            PageHost.Opacity = 1;
            pagePosition.X = pagePosition.Y = 0;
            return;
        }
        double center = (left + right) / 2;
        double travel = target + tabWidth / 2 - center;
        double duration = .185 + .046 * Math.Min(3, Math.Abs(travel) / tabWidth);
        double tangent = interrupted ? lensVelocity * duration : 0;
        // Keep a short braking distance on a reversal, even after a full-width sweep.
        double limit = tangent * travel < 0 ? tabWidth * .55 : 2.8 * Math.Abs(travel);
        tangent = Math.Clamp(tangent, -limit, limit);
        double startWidth = right - left;
        double stretch = Math.Min(7, .045 * Math.Abs(travel));
        double entryX = interrupted ? pagePosition.X : Math.Sign(next - old) * 6;
        double opacity = interrupted ? PageHost.Opacity : .90;
        Motion.Play(Lens, duration, t =>
        {
            // Cubic Hermite: carry the painted velocity into a retarget and arrive at rest.
            double u = 1 - t, ease = MotionTimeline.Smooth(t);
            double position = center + travel * ease + tangent * t * u * u;
            lensVelocity = (6 * travel * t * u + tangent * u * (1 - 3 * t)) / duration;
            double width = MotionTimeline.Mix(startWidth, tabWidth, ease) + stretch * 16 * t * t * u * u;
            double x = Math.Clamp(position - width / 2, 0, tabs.Count * tabWidth - width);
            PositionLens(x, width);
            double enter = MotionTimeline.Ease(Math.Min(1, t * 1.4));
            PageHost.Opacity = MotionTimeline.Mix(opacity, 1, enter);
            pagePosition.X = entryX * (1 - enter);
            pagePosition.Y = 0;
        });
    }
    private void PositionLens(double x, double width)
    {
        lensX = x;
        lensWidth = width;
        double inset = (Island.Height - Lens.Height) / 2;
        Lens.Width = width - 2 * inset;
        lensTransform.X = x + inset;
        // Keep both text runs still. Only the ink under the moving lens changes.
        NavInk.Clip = new RectangleGeometry(new Rect(lensTransform.X, inset, Lens.Width, Lens.Height))
        {
            RadiusX = Lens.Height / 2, RadiusY = Lens.Height / 2
        };
    }
    private void Maximize() => WindowState = WindowState == WindowState.Maximized ? WindowState.Normal : WindowState.Maximized;
    private static Control Header(string title, string subtitle, string? shortHint = null) =>
        PageHeading(title, Text(subtitle, 14, Muted), shortHint: shortHint);
    private void UpdateFolderLabel(double width)
    {
        if (!FolderButton.IsVisible)
            return;
        var name = Path.GetFileName(Path.TrimEndingDirectorySeparator(folder));
        if (name.Length == 0)
            name = folder;
        var full = T("保存到   ") + name;
        FolderPath.Text = width < 590 ? name : full;
        Avalonia.Automation.AutomationProperties.SetName(FolderButton, full);
    }
    private void ShowStatus()
    {
        EngineLabel.Text = ready ? T("核心已连接") : T("核心已断开");
        Led.Fill = Brush.Parse(ready ? "#598D80" : "#BC633D");
        FolderButton.IsVisible = accepted && folder.Length > 0;
        UpdateFolderLabel(Bounds.Width);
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
                SelectionTray.IsEnabled = false;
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
                RemoveJob(value.ToString());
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
        NoticeText.Text = EngineMessage(message);
        ShowQueue.IsVisible = queue;
        CancelSetup.IsVisible = false;
        Notice.Background = Brush.Parse(error ? "#F7EAE0" : "#E2EFEB");
        NoticeIcon.Content = Icon(error ? "alert" : "check", error ? Brush.Parse("#895631") : Teal, 18);
        SetNotice(true);
    }
    private void DismissNotice() => SetNotice(false);
    private void SetNotice(bool show, bool animate = true)
    {
        if (!show && !Notice.IsVisible)
            return;
        double from = NoticeHost.Fraction;
        double to = show ? 1 : 0;
        Notice.IsHitTestVisible = show;
        if (show)
            Notice.IsVisible = true;
        if (!animate || reduceMotion || from == to || LiveHost.IsVisible)
        {
            Motion.Cancel(NoticeHost);
            NoticeHost.SetFraction(to);
            Notice.IsVisible = show;
            return;
        }
        double duration = .09 + (show ? .14 : .10) * Math.Abs(to - from);
        Motion.Play(NoticeHost, duration, t =>
        {
            NoticeHost.SetFraction(MotionTimeline.Mix(from, to, MotionTimeline.Smooth(t)));
            if (t >= 1 && !show)
                Notice.IsVisible = false;
        });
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
