using System.Diagnostics;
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
        var intro = Header(T("下载工作台"), T("粘贴链接，选择要保存的视频、音频或文件。"),
            shortHint: T("粘贴链接，选择要保存的内容。"));
        var entryIcon = Icon("link", Teal, 22);
        inspectButton = Button(T("识别链接"), () => Do(() => Inspect(false)), "primary");
        var inspectLabel = Text(T("识别链接"), 15, Brushes.White, true);
        var arrow = Icon("arrow", Brushes.White, 18);
        inspectButton.Content = Row(12, inspectLabel, arrow);
        ToolTip.SetTip(inspectButton, T("识别链接"));
        Avalonia.Automation.AutomationProperties.SetAutomationId(link, "ufd-link");
        Avalonia.Automation.AutomationProperties.SetName(link, T("资源链接"));
        Avalonia.Automation.AutomationProperties.SetLiveSetting(heroStatus, Avalonia.Automation.AutomationLiveSetting.Polite);
        ToolTip.SetTip(link, OperatingSystem.IsMacOS() ? T("定位链接输入框  ⌘L") : T("定位链接输入框  Ctrl+L"));
        link.SizeChanged += (_, e) =>
        {
            double required = IsPack(Language) ? 245 * LabelScale : Language switch { "fr" => 320, "en" => 266, _ => 228 };
            link.PlaceholderText = e.NewSize.Width < required ? T("粘贴链接") : T("粘贴网页、分享链接或文件地址");
        };
        link.KeyDown += (_, e) => { if (e.Key == Key.Enter && !resolving) { e.Handled = true; Do(() => Inspect(false)); } };
        var focusScale = new ScaleTransform(0, 1);
        var focusLine = new Border
        {
            Name = "LinkFocusLine", Height = 2, Margin = new Thickness(3, 0),
            VerticalAlignment = VerticalAlignment.Bottom, Background = Teal, CornerRadius = new CornerRadius(1),
            RenderTransform = focusScale, RenderTransformOrigin = new RelativePoint(0, 1, RelativeUnit.Relative),
            IsHitTestVisible = false
        };
        var field = new Grid { Children = { link, focusLine } };
        var hint = Button(OperatingSystem.IsMacOS() ? "⌘ L" : "Ctrl + L", () => { link.Focus(); link.SelectAll(); }, "flat");
        hint.FontSize = 12;
        hint.Padding = new Thickness(9, 5);
        ToolTip.SetTip(hint, ToolTip.GetTip(link));
        var context = new Grid { Children = { hint, heroStatus } };
        var clearLink = Button("", () => { link.Text = ""; link.Focus(); }, "flat");
        SetGlyph(clearLink, "close", T("清空链接"));
        clearLink.Height = clearLink.Width = 36;
        var entry = Columns("Auto,*,Auto,Auto,Auto", entryIcon, field, context, clearLink, inspectButton);
        entry.ColumnSpacing = 10;
        var input = new Border
        {
            CornerRadius = new CornerRadius(16),
            BorderThickness = new Thickness(1),
            BorderBrush = Palette.Brush("#C9DBD4"),
            Background = Palette.Brush("#F2F7F3"),
            BoxShadow = BoxShadows.Parse("inset 0 2 5 0 #1F244D40, 0 1 0 0 #FFFFFFFF"),
            Child = entry
        };
        input.PointerPressed += (_, e) =>
        {
            if (!e.Handled && e.GetCurrentPoint(input).Properties.IsLeftButtonPressed)
                link.Focus();
        };
        void FocusField(bool focused)
        {
            input.BorderBrush = focused ? Teal : Palette.Brush("#C9DBD4");
            input.BoxShadow = BoxShadows.Parse(focused ? "inset 0 2 4 0 #17223029, 0 0 0 3 #223A8E78"
                : "inset 0 2 5 0 #1F244D40, 0 1 0 0 #FFFFFFFF");
            double from = focusScale.ScaleX;
            Motion.Play(focusLine, focused ? .26 : .16, t =>
                focusScale.ScaleX = MotionTimeline.Mix(from, focused ? 1 : 0, MotionTimeline.Ease(t)));
        }
        link.GotFocus += (_, _) => FocusField(true);
        link.LostFocus += (_, _) => FocusField(false);
        var quickDownload = Quick("clipboard", T("粘贴并下载"), () => Do(QuickDownload));
        bool compactShortcuts = false;
        void ReflectStatus()
        {
            bool empty = string.IsNullOrWhiteSpace(link.Text);
            hint.IsVisible = !resolving && empty && !link.IsFocused;
            heroStatus.IsVisible = resolving || !empty;
            clearLink.IsVisible = !resolving && !empty;
            context.IsVisible = input.Bounds.Width >= 680 && (hint.IsVisible || heroStatus.IsVisible);
        }
        input.SizeChanged += (_, _) => ReflectStatus();
        link.GotFocus += (_, _) => ReflectStatus();
        link.LostFocus += (_, _) => ReflectStatus();
        heroStatus.PropertyChanged += (_, e) => { if (e.Property == TextBlock.TextProperty) ReflectStatus(); };
        void UpdateShortcut()
        {
            bool paste = string.IsNullOrWhiteSpace(link.Text);
            var label = paste ? T("粘贴并下载") : T("直接下载");
            if (!resolving)
                heroStatus.Text = paste ? T("准备就绪") : T("链接已填入");
            var caption = (TextBlock)((StackPanel)quickDownload.Content!).Children[1];
            caption.Text = compactShortcuts && Language != DefaultLanguage
                ? (paste ? T("粘贴下载") : T("立即下载")) : label;
            ToolTip.SetTip(quickDownload, caption.Text == label ? null : label);
            Avalonia.Automation.AutomationProperties.SetName(quickDownload, label);
            ReflectStatus();
        }
        link.TextChanged += (_, _) => UpdateShortcut();
        UpdateShortcut();
        var shortcuts = new List<Button> { quickDownload,
            Quick("batch", T("批量链接"), () => Navigate(2)), Quick("torrent", T("种子文件"), () => Do(() => Import(true))),
            Quick("folder", T("本地素材"), () => Do(() => Import(false))) };
        if (OperatingSystem.IsWindows())
            shortcuts.Insert(1, Quick("globe", T("内置网页"), () => Do(async () =>
            {
                string input = link.Text?.Trim() ?? "";
                var url = input.Length == 0 ? liveWeb?.Current : WebAddress(AddressFromShare(input));
                if (url == null)
                {
                    link.Focus();
                    throw new IOException(T("请输入完整的 HTTP 或 HTTPS 地址。"));
                }
                await OpenLivePage(url);
            })));
        var quick = Columns(string.Join(",", shortcuts.Select(_ => "*")), [.. shortcuts]);
        quick.ColumnSpacing = 0;
        for (int i = 0; i < shortcuts.Count - 1; i++)
        {
            var seam = new Border { Background = Edge, Width = 1, Height = 18,
                HorizontalAlignment = HorizontalAlignment.Right, IsHitTestVisible = false };
            Grid.SetColumn(seam, i);
            quick.Children.Add(seam);
        }
        var sheet = new Border { Classes = { "sheet" }, IsHitTestVisible = false };
        var entries = Stack(10, intro, input, quick);
        var composer = new Border { Child = entries };
        var hero = Card(new Grid { Children = { sheet, composer } }, 0);
        hero.CornerRadius = new CornerRadius(20);
        var filters = new WrapPanel { ItemSpacing = 1 };
        var choices = new[] { ("all", T("全部")), ("active", T("进行中")), ("held", T("待确认")) };
        for (int i = 0; i < choices.Length; i++)
        {
            var (key, label) = choices[i];
            var b = Button(label, () =>
            {
                if (queueFilter == key)
                    return;
                CancelQueueReflow();
                queueFilter = key;
                queuePage = 0;
                RefreshQueue();
                RevealRows(taskList);
            }, "choice");
            filters.Children.Add(b);
            queueTabs[i] = b;
        }
        var queueTitle = Text(T("任务队列"), 17, Ink, true);
        var find = Button("", () => ToggleQueueSearch(!queueSearch.IsVisible), "flat");
        SetGlyph(find, "search", T("搜索任务"));
        find.Height = find.Width = 38;
        var head = AdaptivePair(Row(5, Icon("queue", Teal, 21), queueTitle, queueCount, find, BatchMenu()),
            SegmentStrip(filters), Language == DefaultLanguage ? 424 : 525);
        var searchStrip = BuildQueueTools(find);
        head.SizeChanged += (_, e) =>
        {
            bool shortTitle = Language != DefaultLanguage && e.NewSize.Width < 505;
            queueTitle.Text = shortTitle ? T("队列") : T("任务队列");
            foreach (var tab in queueTabs)
                tab.Padding = shortTitle ? new Thickness(8, 6) : new Thickness(12, 6);
        };
        head.MinHeight = 42;
        taskList.Spacing = 0;
        var rule = Divider();
        var jobsPane = new Grid
        {
            RowDefinitions = new RowDefinitions("Auto,Auto,Auto,*"),
            Children = { head, searchStrip, rule, taskList }
        };
        Grid.SetRow(searchStrip, 1);
        Grid.SetRow(rule, 2);
        Grid.SetRow(taskList, 3);
        var queue = Card(jobsPane);
        Avalonia.Automation.AutomationProperties.SetAutomationId(queue, "ufd-queue");
        taskList.DetachedFromVisualTree += (_, _) => CancelQueueReflow();
        queue.ClipToBounds = true;
        var workspace = Columns("3*,2*", queue, network);
        workspace.RowDefinitions = new RowDefinitions("Auto,Auto");
        var dashboard = Stack(18, hero, workspace);
        bool? split = null;
        void FitSpacing()
        {
            double room = ExtraSpace;
            bool shortWindow = CompactHeight;
            bool compact = compactShortcuts || !wideQueue && Bounds.Height < 750;
            intro.IsVisible = !shortWindow;
            inspectButton.MinHeight = shortWindow ? 44 : 48;
            input.Padding = shortWindow ? new Thickness(16, 5, 5, 5) : new Thickness(18, 7, 7, 7);
            dashboard.Spacing = shortWindow ? 10 : wideQueue ? 18 + Math.Round(room / 2) : 14;
            workspace.ColumnSpacing = wideQueue ? dashboard.Spacing : 0;
            workspace.RowSpacing = wideQueue ? 0 : dashboard.Spacing;
            bool queueFirst = !wideQueue && Bounds.Height < 520;
            Grid.SetRow(queue, wideQueue || queueFirst ? 0 : 1);
            Grid.SetRow(network, queueFirst ? 1 : 0);
            entries.Spacing = shortWindow ? 6 : compact ? 8 : 10 + Math.Round(room / 2);
            composer.Padding = shortWindow ? new Thickness(14, 8, 14, 6)
                : compact ? new Thickness(16, 12, 16, 8)
                : new Thickness(22 + room, 16 + room, 22 + room, 12 + room);
            queue.Padding = wideQueue ? new Thickness(20, 16, 20, 10)
                : shortWindow ? new Thickness(16, 8, 16, 3) : new Thickness(16, 12, 16, 8);
            rule.Margin = !wideQueue && shortWindow ? new Thickness(0, 5, 0, 0) : new Thickness(0, 10, 0, 4);
            network.SetRibbon(!wideQueue, room, shortWindow);
            // Keep the board steady as the first three jobs arrive. Leave
            // a gutter above the footer and let long queues grow independently.
            double available = Bounds.Height - Caption.Height - Footer.Height - PageHost.Margin.Top
                - hero.Bounds.Height - dashboard.Spacing - 26;
            network.MinHeight = wideQueue ? Math.Clamp(available, 0, 362 + 2 * room) : 0;
        }
        SizeChanged += (_, _) => FitSpacing();
        workspace.SizeChanged += (_, e) =>
        {
            bool sideBySide = e.NewSize.Width >= (Language == DefaultLanguage ? 796 : 850);
            network.VerticalAlignment = sideBySide && e.NewSize.Height > 395
                ? VerticalAlignment.Top : VerticalAlignment.Stretch;
            if (split == sideBySide)
                return;
            split = sideBySide;
            wideQueue = sideBySide;
            singleRow?.SetFeatured(wideQueue);
            if (emptyMark != null)
                emptyMark.IsVisible = wideQueue;
            workspace.ColumnDefinitions = new ColumnDefinitions(sideBySide ? "3*,2*" : "*");
            FitSpacing();
            Grid.SetColumn(network, sideBySide ? 1 : 0);
        };
        bool? lastCompact = null;
        hero.SizeChanged += (_, e) =>
        {
            bool narrow = e.NewSize.Width < (Language == DefaultLanguage ? 655 : 955);
            bool compact = e.NewSize.Width < (Language == DefaultLanguage ? 480 : 620);
            arrow.IsVisible = !compact;
            inspectLabel.Text = compact && Language != DefaultLanguage ? T("识别") : T("识别链接");
            inspectButton.Padding = narrow ? new Thickness(12, 9) : new Thickness(22, 10);
            if (lastCompact == narrow)
            {
                FitSpacing();
                return;
            }
            lastCompact = compactShortcuts = narrow;
            foreach (var shortcut in shortcuts)
            {
                var item = (StackPanel)shortcut.Content!;
                item.Orientation = narrow ? Orientation.Vertical : Orientation.Horizontal;
                item.Spacing = narrow ? 4 : 9;
                var label = (TextBlock)item.Children[1];
                label.FontSize = narrow ? 13 : 14;
                label.TextAlignment = TextAlignment.Center;
                shortcut.Padding = narrow ? new Thickness(2, 5) : new Thickness(5);
            }
            UpdateShortcut();
            FitSpacing();
        };
        return dashboard;
    }
    private static Button Quick(string icon, string title, Action action)
    {
        var b = Button(title, action, "quick");
        b.HorizontalAlignment = HorizontalAlignment.Stretch;
        b.HorizontalContentAlignment = HorizontalAlignment.Center;
        b.Content = Row(9, Icon(icon, Teal, 20), Text(title, 14, Ink));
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
        DismissNotice();
        if (media && page == 1)
            Alert(T("正在查找更多素材…"), false);
        try
        {
            var result = await core.Call("inspect", new
            {
                url,
                local,
                media,
                fresh = media || (page == 1 && supplied != null)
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
            Title = torrent ? T("选择种子文件") : T("导入本地素材"),
            AllowMultiple = !torrent,
            FileTypeFilter = [new FilePickerFileType(torrent ? "BitTorrent" : T("所有支持的素材")){
                Patterns = torrent ? ["*.torrent"] : MaterialTypes.ImportPatterns }]
        });
        if (files.FirstOrDefault()?.TryGetLocalPath() is not { } path)
            return;
        if (torrent)
        {
            await Download(new JsonObject { ["url"] = LocalFileUri(path).AbsoluteUri, ["title"] = Path.GetFileName(path), ["kind"] = "file" });
            return;
        }
        var imports = new JsonArray();
        foreach (var file in files)
        {
            if (file.TryGetLocalPath() is { } localPath && LocalAsset(localPath) is { } asset)
                imports.Add(asset);
        }
        if (imports.Count != 0)
            SetDiscovery(new JsonObject { ["title"] = T("本地素材"), ["assets"] = imports }, null);
    }
    internal static JsonObject? LocalAsset(string path)
    {
        if (MaterialTypes.LocalKind(path) is not { } kind) return null;
        string role = MaterialTypes.StaticKind(path) switch
        {
            "font" => "fonts",
            "graphics" => "graphics",
            "pdf" or "book" => Path.GetExtension(path).Equals(".zip", StringComparison.OrdinalIgnoreCase) ? "archives" : "documents",
            "text" => Path.GetExtension(path).ToLowerInvariant() switch
            {
                ".txt" or ".md" or ".markdown" or ".rst" or ".tex" => "documents",
                ".csv" or ".json" or ".tsv" or ".xml" or ".yaml" or ".yml" or ".jsonl" => "data",
                _ => "source"
            },
            _ => ""
        };
        var asset = new JsonObject { ["url"] = LocalFileUri(path).AbsoluteUri, ["title"] = Path.GetFileName(path), ["kind"] = kind };
        if (role.Length > 0) asset["context"] = new JsonObject { ["role"] = role, ["detail"] = Path.GetExtension(path).TrimStart('.').ToUpperInvariant() };
        return asset;
    }
    private Task<JsonNode?> Download(JsonNode asset, object? action = null, string? origin = null, string? basename = null, string? collection = null, bool smart = false, int? ordinal = null) =>
        core.Call("download", new
        {
            asset, basename, collection, smart, ordinal,
            page = origin ?? (asset.Parent?.Parent == discovery && discovery != null ? WebAddress(source)?.AbsoluteUri : null),
            action = action ?? new
            {
                kind = "original"
            },
            local,
            peers
        });
    internal void PutJob(JsonNode n)
    {
        var id = Str(n, "id");
        if (id.Length == 0)
            return;
        bool added = !jobs.TryGetValue(id, out var row);
        if (added)
            jobs[id] = row = new JobRow(id, TaskAction);
        var old = row!.Phase;
        var matched = !added && MatchesQueue(old, row.File);
        row.Update(n, reduceMotion);
        bool enters = !matched && MatchesQueue(row.Phase, row.File);
        bool leaves = matched && !MatchesQueue(row.Phase, row.File);
        if (dashboard != null && (added || enters || leaves))
        {
            if (enters || leaves)
                CaptureQueuePositions();
            RefreshQueue();
        }
        if (page == 0 && enters && row.HasView && row.View.Parent == taskList)
        {
            if (oldRows == null)
                Reveal(row.View, 7);
            else
            {
                row.View.RenderTransform = null;
                var entering = row.View;
                Motion.Play(entering, .24, t => entering.Opacity =
                    MotionTimeline.Smooth(Math.Clamp((t - .38) / .62, 0, 1)));
            }
        }
        else if (page == 0 && old != row.Phase && row.HasView && row.View.Parent == taskList)
            Reveal(row.Badge, 2);
        if (ready && (added || old != row.Phase))
            RefreshMeter();
    }
    private async Task TaskAction(JobRow row, string action)
    {
        if (!actingOnJobs.Add(row.Id)) return;
        try
        {
            switch (action)
            {
                case "folder":
                    await OpenFolder(Path.GetDirectoryName(row.File) ?? folder);
                    break;
                case "open":
                    var path = row.File;
                    if (row.Phase != "complete" || !JobRow.Openable(path) || !Path.IsPathFullyQualified(path)
                        || !File.Exists(path) || File.GetAttributes(path).HasFlag(FileAttributes.ReparsePoint))
                        throw new IOException(T("文件无法打开"));
                    // Keep the Windows file pinned across the async check and shell handoff.
                    using (File.OpenHandle(path, FileMode.Open, FileAccess.Read, FileShare.Read))
                    {
                        var verified = (await core.Call("verify-open", new { task = row.Id }))?.GetValue<string>();
                        if (string.IsNullOrEmpty(verified) || verified != path || row.Phase != "complete"
                            || row.File != path || !jobs.TryGetValue(row.Id, out var current) || current != row)
                            throw new IOException(T("文件无法打开"));
                        Process.Start(new ProcessStartInfo(ShellPath(verified)) { UseShellExecute = true, Verb = "open" })?.Dispose();
                    }
                    break;
                case "inspect":
                    await Inspect(false, supplied: row.Webpage);
                    break;
                case "nvidia-vsr":
                    await SuperResolve(row);
                    break;
                case "preview-job" when row.Live:
                    var entry = await core.Call("live-source", new { task = row.Id });
                    if (page != 0 || closing || !jobs.ContainsKey(row.Id)) break;
                    var sourceAsset = new JsonObject { ["kind"] = MaterialTypes.LocalKind(row.File),
                        ["title"] = Path.GetFileName(row.File), ["url"] = Str(entry, "url") };
                    Navigate(1, false);
                    OpenEditor(new MaterialSet(sourceAsset, entry?["page"]?.ToString(), []) { LiveTask = row.Id }, null, null);
                    break;
                case "preview-job":
                    if (MaterialTypes.StaticKind(row.File) != null && LocalAsset(row.File) is { } file)
                    {
                        if (row.Phase != "complete" || !jobs.TryGetValue(row.Id, out var visible) || visible != row)
                            throw new IOException(T("文件无法打开"));
                        Navigate(1, false);
                        OpenEditor(new MaterialSet(file, null, []) { SourceJob = row.Id }, null, null);
                        break;
                    }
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
        finally { actingOnJobs.Remove(row.Id); }
    }
    private bool MatchesQueue(string phase, string path) =>
        (queueTerm.Length == 0 || Path.GetFileName(path).Contains(queueTerm, StringComparison.OrdinalIgnoreCase)) && queueFilter switch
    {
        "active" => JobRow.IsActive(phase),
        "held" => phase is "awaiting-scan" or "quarantined",
        _ => true
    };
    private Control? emptyQueue;
    private EmptyMark? emptyMark;
    private string? emptyFilter;
    private bool wideQueue;
    private JobRow? singleRow;
    private List<(Control Row, double Center)>? oldRows;
    internal void RemoveJob(string id)
    {
        if (!jobs.Remove(id, out var removed))
            return;
        bool visible = removed.HasView && removed.View.Parent == taskList;
        if (visible)
            CaptureQueuePositions();
        RefreshQueue();
        RefreshMeter();
        if (visible && emptyQueue?.Parent == taskList)
            Reveal(emptyQueue, 7);
    }

    // Capture once per layout pass, even when a batch of notifications arrives.
    // Centering and wrapped labels make the removed row's height a poor estimate.
    private void CaptureQueuePositions()
    {
        if (oldRows != null || page != 0 || reduceMotion || !taskList.IsEffectivelyVisible ||
            taskList.TranslatePoint(default, Scroll) is not { } origin)
            return;
        foreach (var row in taskList.Children)
        {
            if (origin.Y + row.Bounds.Top > Scroll.Bounds.Height + 100)
                break;
            if (row == emptyQueue || row.Bounds.Height <= 0 || origin.Y + row.Bounds.Bottom < -100)
                continue;
            double offset = (row.RenderTransform as TranslateTransform)?.Y ?? 0;
            (oldRows ??= []).Add((row, taskList.Bounds.Y + row.Bounds.Center.Y + offset));
        }
        if (oldRows != null)
            taskList.LayoutUpdated += SettleQueue;
    }

    private void CancelQueueReflow()
    {
        taskList.LayoutUpdated -= SettleQueue;
        oldRows = null;
    }

    private void SettleQueue(object? sender, EventArgs args)
    {
        var positions = oldRows;
        CancelQueueReflow();
        if (positions == null || page != 0 || reduceMotion)
            return;
        foreach (var (row, center) in positions)
        {
            if (row.Parent != taskList)
                continue;
            double start = center - taskList.Bounds.Y - row.Bounds.Center.Y;
            if (Math.Abs(start) < .5)
                continue;
            start = Math.Clamp(start, -120, 120);
            var offset = row.RenderTransform as TranslateTransform ?? new TranslateTransform();
            row.RenderTransform = offset;
            double alpha = row.Opacity;
            Motion.Play(row, .24, t =>
            {
                double eased = MotionTimeline.Ease(t);
                offset.Y = start * (1 - eased);
                row.Opacity = MotionTimeline.Mix(alpha, 1, eased);
            });
        }
    }
    private void RefreshQueue()
    {
        if (queueTabs[0] == null)
            return;
        var matches = jobs.Values.Where(j => MatchesQueue(j.Phase, j.File)).OrderByDescending(j => j.Order).ToArray();
        var shown = QueuePage(matches);
        queueCount.Text = matches.Length.ToString();
        queueCount.IsVisible = jobs.Count > 0;
        for (int i = 0; i < 3; i++)
        {
            var b = queueTabs[i];
            var s = i == (queueFilter == "active" ? 1 : queueFilter == "held" ? 2 : 0);
            SelectChoice(b, s);
        }
        taskList.VerticalAlignment = VerticalAlignment.Center;
        var only = matches.Length == 1 ? shown[0] : null;
        if (only != singleRow)
        {
            singleRow?.SetFeatured(false);
            singleRow = only;
            singleRow?.SetFeatured(wideQueue);
        }
        foreach (var row in attachedJobs)
            if (!shown.Contains(row)) row.ReleaseView();
        attachedJobs = shown;
        var emptyKey = queueTerm.Length == 0 ? queueFilter : "search";
        if (shown.Length == 0 && emptyQueue?.Parent == taskList && emptyFilter == emptyKey)
            return;
        if (shown.Length == 0)
        {
            emptyMark = new EmptyMark(false) { IsVisible = wideQueue };
            var words = Stack(6, Text(emptyKey switch
            {
                "search" => T("没有匹配的任务"),
                "active" => T("当前没有进行中的任务"),
                "held" => T("当前没有待确认的文件"),
                _ => T("还没有下载任务")
            }, 16, Ink, true),
                Text(emptyKey == "search" ? T("换个文件名，或按 Esc 清除搜索。") : queueFilter == "all" ? T("识别链接并选好素材后，进度会显示在这里。") : T("切换到「全部」可查看其他任务。"), 13, Muted));
            foreach (var line in words.Children.OfType<TextBlock>())
                line.TextAlignment = TextAlignment.Center;
            var center = Stack(7, emptyMark, words);
            center.HorizontalAlignment = HorizontalAlignment.Center;
            var blank = new Border { Child = center, Padding = new Thickness(8, 10) };
            taskList.Children.Clear();
            taskList.Children.Add(blank);
            emptyQueue = blank;
            emptyFilter = emptyKey;
            return;
        }
        emptyQueue = emptyMark = null;
        var visible = shown.Select(j => j.View).ToHashSet();
        for (int i = taskList.Children.Count - 1; i >= 0; i--)
            if (taskList.Children[i] is not Border view || !visible.Contains(view))
                taskList.Children.RemoveAt(i);
        for (int i = 0; i < shown.Length; i++)
        {
            shown[i].View.BorderThickness = i < shown.Length - 1 ? new Thickness(0, 0, 0, 1) : default;
            if (shown[i].View.Parent != taskList)
                taskList.Children.Insert(i, shown[i].View);
        }
    }
    private void RefreshMeter()
    {
        bool active = false;
        int downloading = 0;
        double speed = 0, received = 0, total = 0;
        bool known = true;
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
                if (updateMini != null)
                {
                    known &= job.Total > 0;
                    received += job.Received;
                    total += job.Total;
                }
            }
        }
        updateMini?.Invoke(speed, downloading, received, known ? total : 0);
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

internal sealed class JobRow(string id, Func<JobRow, string, Task> action)
{
    public string Id { get; } = id;
    public long Order { get; } = Stopwatch.GetTimestamp();
    public string Phase { get; private set; } = "";
    public string File { get; private set; } = "";
    public string Webpage { get; private set; } = "";
    public static bool IsActive(string phase) => phase is "queued" or "downloading" or "processing" or "verifying" or "scanning";
    public bool Active => IsActive(Phase);
    public double Speed => Phase == "downloading" && Stopwatch.GetElapsedTime(stamp).TotalSeconds < 1.2 ? rate : 0;
    private double rate; private long stamp;
    internal double Received { get; private set; }
    internal double Total { get; private set; }
    internal ulong? Remaining { get; private set; }
    internal double? ProcessingFraction { get; private set; }
    internal string? EngineDetail { get; private set; }
    internal JsonNode? Measurements { get; private set; }
    internal bool Live => Phase == "downloading" && Measurements?["live_preview"]?.GetValue<bool>() == true;
    internal long DownloadMs { get; private set; }
    internal bool? Limited { get; private set; }
    internal string? Entries { get; private set; }
    internal string? Samples { get; private set; }
    private JobCard? card;
    public bool HasView => card != null;
    public Border View => Card.View;
    public Border Badge => Card.Badge;
    private JobCard Card => card ??= new JobCard(this, action);
    public void ReleaseView() => card = null;
    public void SetFeatured(bool value) => Card.SetFeatured(value);

    // Keep state for every job, including those outside the current page.
    // Progress updates can omit the path, size or previous HTTP observations.
    public void Update(JsonNode n, bool reduced)
    {
        var old = (Phase, File, Webpage, Live);
        if (n["path"] is { } path) File = path.ToString();
        if (n is JsonObject record && record.ContainsKey("webpage"))
            Webpage = record["webpage"]?.ToString() ?? "";
        if (n["received"] is { } bytes)
            Received = bytes.GetValue<double>();
        if (n is JsonObject progress && progress.ContainsKey("total"))
            Total = progress["total"]?.GetValue<double>() ?? 0;
        var next = n["phase"]?.ToString() ?? "failed";
        if (next == "queued" && Phase != next) { Measurements = null; DownloadMs = 0; }
        if (n["insights"] is JsonObject observation) Measurements = observation.DeepClone();
        if (n["elapsed_ms"]?["downloading"] is JsonNode elapsed) DownloadMs = elapsed.GetValue<long>();
        Phase = next;
        rate = n["recent_bytes"]?.GetValue<double>() ?? 0;
        stamp = Stopwatch.GetTimestamp();
        Remaining = n["remaining_seconds"]?.GetValue<ulong>();
        ProcessingFraction = n["processing_fraction"]?.GetValue<double>();
        EngineDetail = n["detail"]?.ToString();
        var report = n["archive_inspection"];
        Limited = report?["limited"]?.GetValue<bool>();
        Entries = report?["zip_entries"]?.ToString();
        Samples = report?["sampled_entries"]?.ToString();
        card?.Apply(old != (Phase, File, Webpage, Live), reduced);
    }

    internal double Age => Stopwatch.GetElapsedTime(stamp).TotalSeconds;
    public void ExpireRecent(bool reduced)
    {
        if (!Active)
            return;
        double age = Stopwatch.GetElapsedTime(stamp).TotalSeconds;
        if (Phase == "downloading" && rate > 0 && age >= 1)
        {
            rate = 0;
            card?.UpdateBar(0, reduced);
        }
        card?.UpdateEta(age);
    }
    public static bool Openable(string file) => new[] { ".mp4", ".mp3", ".wav", ".webm", ".m4a", ".flac", ".mkv", ".mov", ".png", ".jpg", ".jpeg", ".webp", ".pdf" }.Contains(Path.GetExtension(file), StringComparer.OrdinalIgnoreCase);
}

internal sealed class JobCard
{
    private readonly JobRow job;
    private string File => job.File;
    private string Phase => job.Phase;
    private string Webpage => job.Webpage;
    public readonly Border View;
    private readonly TextBlock title = Text("", 15, Ink, true), info = Text("", 12, Muted), state = Text("", 12, Teal), detail = Text("", 12, Muted);
    private readonly Button mainAction, folderAction, upscaleAction, previewAction, removeAction;
    public Border Badge { get; }
    private readonly TransferBar bar = new() { Height = 6 };
    private readonly Border fileIcon = new() { VerticalAlignment = VerticalAlignment.Center, CornerRadius = new CornerRadius(12) };
    private readonly StackPanel body;
    private static readonly IBrush Normal = Palette.Brush("#E4F1EC"), Busy = Palette.Brush("#E5EFF6"),
        Held = Palette.Brush("#F5ECDB"), Error = Palette.Brush("#F6E6E1");
    private string actionKey = "", actionLabel = "";
    private int actionGeneration;
    private bool isUpscaling;
    private readonly TextBlock eta = Text("", 12, Muted);
    public JobCard(JobRow job, Func<JobRow, string, Task> action)
    {
        this.job = job;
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
                "open" => T("正在检查…"),
                _ => T("正在打开…")
            };
            try
            {
                await action(job, key);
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
        folderAction = Button(T("目录"), () => _ = action(job, "folder"), "task");
        SetGlyph(folderAction, "folder", T("目录"));
        previewAction = Button(T("预览"), () => _ = action(job, "preview-job"), "task");
        SetGlyph(previewAction, "preview", T("预览"));
        previewAction.IsVisible = false;
        removeAction = Button(T("移除"), () => { }, "task");
        SetGlyph(removeAction, "close", T("从列表移除"));
        removeAction.Classes.Add("close");
        ToolTip.SetTip(removeAction, T("从列表移除，保留已下载文件"));
        removeAction.Click += async (_, _) =>
        {
            removeAction.IsEnabled = false;
            try { await action(job, "remove-job"); }
            finally { removeAction.IsEnabled = true; }
        };
        upscaleAction = Button(T("RTX 超分"), () => { }, "task");
        upscaleAction.IsVisible = false;
        upscaleAction.Click += async (_, _) =>
        {
            upscaleAction.IsEnabled = false;
            try { await action(job, "nvidia-vsr"); }
            finally { upscaleAction.IsEnabled = true; }
        };
        Badge = new Border { CornerRadius = new CornerRadius(7), Padding = new Thickness(9, 4), Child = state,
            VerticalAlignment = VerticalAlignment.Center };
        var heading = Columns("Auto,*,Auto", fileIcon, title, Badge);
        heading.ColumnSpacing = 9;
        var actions = new WrapPanel { ItemSpacing = 4, LineSpacing = 4, HorizontalAlignment = HorizontalAlignment.Right };
        actions.Children.AddRange([mainAction, previewAction, upscaleAction, folderAction, removeAction]);
        eta.IsVisible = false;
        var summary = new WrapPanel
        {
            VerticalAlignment = VerticalAlignment.Center, ItemSpacing = 16, LineSpacing = 2,
            Children = { info, eta }
        };
        var controls = AdaptivePair(summary, actions, 325, minFirstWidth: 94);
        insightText.IsVisible = false;
        insightText.Margin = new Thickness(8, 6, 8, 6);
        insightButton = Button(T("下载诊断"), () => { }, "flat");
        insightButton.IsVisible = false;
        insightButton.Click += (_, _) =>
        {
            insightText.IsVisible = !insightText.IsVisible;
            insightButton.Content = insightText.IsVisible ? T("收起诊断") : T("下载诊断");
            DrawInsights();
        };
        summary.Children.Add(insightButton);
        body = Stack(6, heading, bar, controls, detail, insightText);
        View = Card(body, 0);
        View.Classes.Add("queueEntry");
        Apply(true, true);
        View.Padding = new Thickness(0, 8);
        View.PropertyChanged += (_, e) =>
        {
            if (e.Property == Visual.OpacityProperty)
                View.IsHitTestVisible = View.Opacity >= .15;
        };
    }

    private readonly TextBlock insightText = Text("", 13, Teal);
    private readonly Button insightButton;
    private void DrawInsights()
    {
        if (!insightText.IsVisible) return;
        var lines = new List<string>();
        if (job.Measurements is { } m)
        {
            long N(string key) => m[key]?.GetValue<long>() ?? 0;
            if (m["range_mode"]?.GetValue<bool>() == true)
            {
                lines.Add(T("HTTP 分段 · 峰值 {0} 路任务 · {1} 个可用来源", N("peak_tasks"), N("sources")));
                if (N("best_rate") > 0)
                    lines.Add(T("采样峰值 {0}/s · 当时有 {1} 路分段任务", Bytes(N("best_rate")), N("sampled_tasks")));
                lines.Add(T("分块目标 {0} · 慢块拆分 {1} 次", Bytes(N("target_bytes")), N("handovers")));
                if (N("resumed_bytes") > 0) lines.Add(T("已校验并复用 {0}", Bytes(N("resumed_bytes"))));
                if (m["warm_start"]?.GetValue<bool>() == true) lines.Add(T("已复用近期线路数据"));
                if (N("limit_events") > 0) lines.Add(T("本次检测到来源限流信号"));
                if (m["whole_fallback"]?.GetValue<bool>() == true) lines.Add(T("来源返回完整文件，已切换为整体传输。"));
            }
            else lines.Add(T("HTTP 整体传输 · 本次未采用分段"));
        }
        if (job.DownloadMs > 0)
            lines.Add(T("累计传输用时 {0} 秒", (job.DownloadMs / 1000d).ToString("0.###")));
        insightText.Text = lines.Count == 0 ? T("暂无 HTTP 分段样本") : string.Join(Environment.NewLine, lines);
    }

    public void SetFeatured(bool featured)
    {
        title.FontSize = featured ? 17 : 15;
        title.TextWrapping = featured ? TextWrapping.Wrap : TextWrapping.NoWrap;
        title.MaxLines = featured ? 2 : 1;
        info.FontSize = eta.FontSize = featured ? 14 : 12;
        fileIcon.Padding = featured ? new Thickness(10) : default;
        fileIcon.Background = featured ? Mist : null;
        body.Spacing = featured ? 18 : 6;
        bar.Height = featured ? 9 : 6;
    }
    public void Apply(bool changed, bool reduced)
    {
        if (changed)
        {
            title.Text = Path.GetFileName(File);
            ToolTip.SetTip(title, File);
            var kind = MaterialTypes.LocalKind(File) ?? (Path.GetExtension(File).ToLowerInvariant() switch
            {
                ".png" or ".jpg" or ".jpeg" or ".webp" or ".gif" or ".avif" => "image",
                _ => "file"
            });
            fileIcon.Child = Icon(kind, Teal, 20);
        }
        insightButton.IsVisible = job.Measurements != null || job.DownloadMs > 0;
        if (!insightButton.IsVisible)
        {
            insightText.IsVisible = false;
            insightButton.Content = T("下载诊断");
        }
        DrawInsights();
        if (changed)
        {
            ToolTip.SetTip(state, null);
            Badge.Background = Phase switch
            {
                "failed" or "quarantined" => Error,
                "paused" or "awaiting-scan" => Held,
                "downloading" or "processing" or "verifying" or "scanning" => Busy,
                _ => Normal
            };
            state.Foreground = Phase switch
            {
                "failed" or "quarantined" => Palette.Brush("#8C4637"),
                "paused" or "awaiting-scan" => Palette.Brush("#825824"),
                "downloading" or "processing" or "verifying" or "scanning" => Palette.Brush("#31667F"),
                _ => Teal
            };
            bar.IsVisible = Phase != "complete";
            (string key, string label) = Phase switch
            {
                _ when job.Active => ("pause", T("暂停")),
                "complete" when JobRow.Openable(File) => ("open", T("打开文件")),
                "complete" => ("", ""),
                _ when Webpage.Length > 0 => ("inspect", T("重新识别")),
                "awaiting-scan" => ("resume", T("重新检查")),
                "paused" or "failed" => ("resume", T("继续")),
                _ => ("", "")
            };
            folderAction.IsVisible = Phase == "complete";
            removeAction.IsVisible = !job.Active;
            upscaleAction.IsVisible = Phase == "complete" && MainWindow.SupportsSuperResolution(File);
            bool document = MaterialTypes.StaticKind(File) != null;
            previewAction.IsVisible = job.Live || Phase == "complete" && (document || MaterialTypes.LocalKind(File) == "video");
            if (previewAction.IsVisible)
                SetGlyph(previewAction, job.Live ? "play" : document ? "focusStill" : "preview",
                    job.Live ? MaterialTypes.LocalKind(File) == "audio" ? T("边下边听") : T("边下边看")
                    : document ? "In Focus" : T("预览"));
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
        bool limited = Phase == "complete" && (job.Limited
            ?? job.EngineDetail?.Contains("压缩包内容未能完整检查", StringComparison.Ordinal) == true);
        detail.Text = job.EngineDetail == null ? null : EngineMessage(job.EngineDetail);
        if (Phase == "complete")
        {
            state.Foreground = limited ? Palette.Brush("#825824") : Teal;
            Badge.Background = limited ? Held : Normal;
            string? report = detail.Text;
            if (job.Entries is { } entries && job.Samples is { } samples)
                report += Environment.NewLine + T("ZIP 共 {0} 项，抽查了 {1} 项的文件头。", entries, samples);
            ToolTip.SetTip(state, report);
        }
        isUpscaling = Phase == "processing" &&
            (job.ProcessingFraction.HasValue || job.EngineDetail?.StartsWith("正在运行 NVIDIA", StringComparison.Ordinal) == true);
        state.Text = Phase switch
        {
            "queued" => T("等待中"),
            "downloading" => T("下载中"),
            "paused" => T("已暂停"),
            "complete" => limited ? T("已完成 · 检查受限") : T("已完成"),
            "verifying" => T("校验中"),
            "processing" => T("处理媒体"),
            "scanning" => T("检查文件"),
            "awaiting-scan" => T("待确认"),
            "quarantined" => T("已隔离"),
            _ => T("未完成")
        };
        info.Text = Phase == "complete" ? Bytes(job.Received) : isUpscaling
            ? job.ProcessingFraction is { } fraction ? T("超分辨率  {0:P0}", fraction) : T("正在准备 RTX 超分辨率…")
            : job.Total > 0 ? $"{Bytes(job.Received)}  /  {Bytes(job.Total)}    ·    {Math.Clamp(job.Received / job.Total, 0, 1):P0}" : Bytes(job.Received);
        detail.IsVisible = limited || (Phase is "failed" or "quarantined" or "awaiting-scan" && !string.IsNullOrEmpty(detail.Text));
        UpdateBar(Phase == "downloading" ? job.Speed : 0, reduced);
        UpdateEta(job.Age);
    }
    internal void UpdateBar(double recentBytes, bool reduced) =>
        bar.Set(Phase == "complete" ? 1 : isUpscaling ? job.ProcessingFraction ?? 0 : job.Total > 0 ? job.Received / job.Total : 0,
            job.Total > 0 ? recentBytes / job.Total : 0, reduced);

    internal void UpdateEta(double age)
    {
        if (job.Remaining is not { } seconds || age >= 3 || Phase is not ("downloading" or "processing"))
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
}

internal sealed class TransferBar : Control
{
    private MeterResponse progress, highlight;
    private double target, recentTarget;
    private static readonly IBrush Track = Glaze("#D5E4DF", "#E5EFEB", "#EAF2EE"),
        Settled = Glaze("#438578", "#216B62", "#1D5E59"),
        Recent = Glaze("#ACE0D9", "#83C9C1", "#7BBDB6");
    public void Set(double fraction, double front, bool reduced)
    {
        double next = Math.Clamp(fraction, 0, 1);
        double nextRecent = Math.Clamp(front, 0, next);
        if (target == next && recentTarget == nextRecent && (!reduced ||
            (progress.Value == next && highlight.Value == nextRecent)))
            return;
        target = next;
        recentTarget = nextRecent;
        var window = TopLevel.GetTopLevel(this) as MainWindow;
        if (reduced || !IsEffectivelyVisible || window == null)
        {
            window?.Motion.Cancel(this);
            Advance(1);
            return;
        }
        window.Motion.Follow(this, .34, Advance);
    }
    private void Advance(double step)
    {
        progress.Advance(target, step);
        highlight.Advance(recentTarget, step);
        InvalidateVisual();
    }
    public override void Render(DrawingContext c)
    {
        var rect = new Rect(Bounds.Size);
        double radius = rect.Height / 2;
        c.DrawRectangle(Track, null, rect, radius, radius);
        double current = progress.Value, recent = highlight.Value;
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
