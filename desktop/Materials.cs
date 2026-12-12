using System.Diagnostics;
using System.Globalization;
using System.Text.Json.Nodes;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Media.Imaging;
using static Ufd.Desktop.Design;

namespace Ufd.Desktop;

public partial class MainWindow
{
    private int visibleLimit = 60, previewSequence;
    private Bitmap? previewBitmap;
    private StackPanel? assetRows, clipSlot;
    private readonly Dictionary<int, CheckBox> checks = [];
    private readonly Dictionary<int, (TextBlock Label, string? Base)> formatLabels = [];
    private bool submitting, reflectingChecks;
    private void ClearAssetView()
    {
        // The model keeps the selection across tabs. Detached controls and their
        // callbacks should not retain thousands of material rows in the background.
        visualSurface = null;
        updateVisualFormats = null;
        checks.Clear();
        formatLabels.Clear();
        assetRows = null;
        clipSlot = null;
        selectedButton = null;
        SelectionTray.IsVisible = false;
        SelectionTray.Content = null;
    }
    private Control BuildAssets()
    {
        ClearAssetView();
        var intro = Header(T("素材选择"), T("查看网页中可保存的内容，按类型筛选后加入下载。"));
        var pageContent = Stack(14, intro);
        if (discovery == null)
        {
            var start = Button(T("前往下载"), () => { Navigate(0); link.Focus(); link.SelectAll(); }, "primary");
            start.HorizontalAlignment = HorizontalAlignment.Center;
            start.Content = Row(10, Text(T("前往下载"), 14, Brushes.White, true), Icon("arrow", Brushes.White));
            start.Margin = new Thickness(0, 12, 0, 0);
            var title = Text(T("先识别一个链接"), 19, Ink, true);
            var hint = Text(T("网页里的视频、音频、图片和文件会汇集在这里。"), 14, Muted);
            title.TextAlignment = hint.TextAlignment = TextAlignment.Center;
            var empty = Stack(8, new EmptyMark(true), title, hint, start);
            empty.Margin = new Thickness(0, 44);
            pageContent.Children.Add(Card(empty));
            return pageContent;
        }
        var assets = discovery["assets"]?.AsArray() ?? [];
        var heading = Text(Str(discovery, "title"), 19, Ink, true);
        heading.TextTrimming = TextTrimming.CharacterEllipsis;
        heading.MaxLines = 2;
        ToolTip.SetTip(heading, heading.Text);
        var sourceLine = Text(T("{0} 项素材", assets.Count), 13, Teal);
        var origin = Stack(4, heading, sourceLine);
        origin.VerticalAlignment = VerticalAlignment.Center;
        var tools = Actions();
        bool offerInstall = false;
        bool hasMedia = assets.Any(a => Str(a, "kind") is "audio" or "video" or "playlist");
        if (Uri.TryCreate(source, UriKind.Absolute, out var url) && url.Scheme is "http" or "https")
        {
            sourceLine.Text = url.Host + "   ·   " + sourceLine.Text;
            var more = Button(T("网页选项"), () => { }, "flat");
            more.MinHeight = 42;
            var moreLabel = MenuLabel(T("网页选项"));
            var moreIcon = Icon("more", Teal, 21);
            more.Content = moreLabel;
            ToolTip.SetTip(more, T("网页选项"));
            pageContent.SizeChanged += (_, e) => more.Content =
                Language != DefaultLanguage && e.NewSize.Width < 490 ? moreIcon : moreLabel;
            var options = new List<MenuItem>();
            void Option(string name, Action run)
            {
                var item = new MenuItem { Header = name };
                item.Click += (_, _) => run();
                options.Add(item);
            }
            Option(T("打开原网页"), () => OpenWeb(url.AbsoluteUri));
            Option(T("更新素材链接"), () => Do(() => Inspect(false, false, url.AbsoluteUri)));
            Option(T("查找更多素材"), () => Do(() => Inspect(false, true, url.AbsoluteUri)));
            if (url.Host is "youtube.com" or "www.youtube.com" or "youtu.be")
                Option(T("打开 YouTube Studio"), () => OpenWeb("https://studio.youtube.com/"));
            bool youtube = url.Host is "youtu.be" or "youtube.com" || url.Host.EndsWith(".youtube.com", StringComparison.OrdinalIgnoreCase);
            offerInstall = url.Scheme == "https" && Capability("installable") && (!Capability("resolver") || (youtube && !Capability("javascript")));
            if (offerInstall && hasMedia)
                Option(T("扩展站点支持"), () => { settingsSection = 2; Navigate(3); });
            var scan = BusyButton(T("图形化查找素材"), T("正在打开…"), () => OpenLivePage(url), "task");
            scan.Content = Row(8, Icon("scan"), Text(T("图形化查找素材"), 14, Teal, true));
            scan.MinHeight = 42;
            tools.Children.Add(scan);
            more.Flyout = new MenuFlyout { ItemsSource = options };
            tools.Children.Add(more);
        }
        var summary = Stack(12, tools.Children.Count == 0 ? origin :
            AdaptivePair(origin, tools, Language == DefaultLanguage ? 600 : 765));
        if (Str(discovery, "note") is { Length: > 0 } note)
            summary.Children.Add(Text(T(note), 13, Muted));
        if (offerInstall && !hasMedia)
            pageContent.Children.Add(Card(MediaInstallPanel(retryUrl: source)));
        clipSlot = Stack(0);
        clipSlot.IsVisible = clipPanel != null;
        pageContent.Children.Add(clipSlot);
        if (clipPanel != null)
            clipSlot.Children.Add(clipPanel);
        if (assets.Count == 0 && visualCapture == null)
        {
            summary.Children.Add(Button(T("浏览器配对与解析组件"), () => { settingsSection = 2; Navigate(3); }, "surface"));
            pageContent.Children.Insert(1, Card(summary));
            return pageContent;
        }
        var filters = new WrapPanel { ItemSpacing = 1, LineSpacing = 2 };
        var filterStrip = SegmentStrip(filters);
        var rule = Divider();
        var sheet = Stack(10, summary, rule);
        var surface = Card(sheet);
        pageContent.Children.Add(surface);
        var filterButtons = new Dictionary<string, Button>();
        var all = new MenuItem { Header = T("全选或取消当前分类") };
        selectedButton = Button(T("下载所选"), () => Do(SubmitSelection), "primary");
        UpdateSelectedButton();
        var clear = new MenuItem { Header = T("清空选择") };
        clear.Click += (_, _) => { chosen.Clear(); SyncChecks(); };
        var selectMenu = Button(T("选择范围"), () => { }, "flat");
        selectMenu.Content = Row(9, Icon("checklist"), MenuLabel(T("选择范围")));
        selectMenu.MinHeight = 42;
        selectMenu.Flyout = new MenuFlyout { ItemsSource = new[] { all, clear } };
        IEnumerable<int> Visible() => Enumerable.Range(0, assets.Count).Where(i => category == "all" || Str(assets[i], "kind") == category || (category == "video" && Str(assets[i], "kind") == "playlist"));
        void Refresh(int revealFrom = -1)
        {
            foreach (var (key, b) in filterButtons)
            {
                SelectChoice(b, key == category);
            }
            var indices = Visible().ToArray();
            checks.Clear();
            formatLabels.Clear();
            assetRows!.Children.Clear();
            if (indices.Length == 0)
            {
                var noMatches = Text(T("当前分类没有素材"), 14, Muted);
                noMatches.TextAlignment = TextAlignment.Center;
                noMatches.Margin = new Thickness(0, 28);
                assetRows.Children.Add(noMatches);
            }
            foreach (int i in indices.Take(visibleLimit))
            {
                var asset = assets[i]!;
                var kind = Str(asset, "kind");
                var title = Str(asset, "title");
                var check = new CheckBox { IsChecked = chosen.Contains(i), Classes = { "surface", "asset" } };
                Avalonia.Automation.AutomationProperties.SetName(check, title);
                check.IsCheckedChanged += (_, _) =>
                {
                    if (reflectingChecks)
                        return;
                    bool marked = check.IsChecked == true;
                    if (marked) chosen.Add(i); else chosen.Remove(i);
                    UpdateSelectedButton();
                    updateVisualFormats?.Invoke();
                    UpdateFormatLabels();
                    visualSurface?.InvalidateVisual();
                };
                checks[i] = check;
                var name = Text(title, 14, Ink, true);
                name.TextTrimming = TextTrimming.CharacterEllipsis;
                name.TextWrapping = TextWrapping.NoWrap;
                ToolTip.SetTip(check, title);
                var label = Text((kind switch
                {
                    "audio" => T("音频"),
                    "video" => T("视频"),
                    "playlist" => T("流媒体"),
                    "image" => T("图片"),
                    _ => T("文件")
                }) +
                    (asset["bytes"] is { } bytes ? "   ·   " + Bytes(bytes.GetValue<double>()) : "") +
                    (asset["companion_audio"] != null ? T("   ·   双轨合并") : ""), 12, Muted);
                if (visualCapture != null || IsLiveMaterials)
                    formatLabels[i] = (label, label.Text);
                var save = Button(T("保存"), () => { }, "task");
                var saveLabel = MenuLabel(T("保存"));
                var smallSave = Row(4, Icon("download"), Icon("chevron", Teal, 13));
                bool compact = false;
                save.Content = saveLabel;
                save.MinHeight = 40;
                ToolTip.SetTip(save, T("保存"));
                var glyph = kind switch
                {
                    "video" or "playlist" => "video",
                    "audio" => "audio",
                    "image" => "image",
                    _ => "file"
                };
                var mark = IconWell(glyph, glyph switch {
                    "video" => "#E2EFEC", "audio" => "#E4EFF6", "image" => "#EBF1DE", _ => "#EEF0EC"
                }, 36);
                var caption = Columns("Auto,*", mark, Stack(3, name, label));
                caption.IsHitTestVisible = false;
                check.Content = caption;
                async Task QueueAsset(object? action = null)
                {
                    save.IsEnabled = false;
                    save.Content = Waiting(T("加入中…"));
                    try
                    {
                        await Download(asset, action);
                        save.Content = T("已加入");
                        await Task.Delay(750);
                    }
                    finally { save.Content = compact ? smallSave : saveLabel; save.IsEnabled = true; }
                }
                var items = new List<MenuItem>();
                void Option(string text, Action act)
                {
                    var m = new MenuItem { Header = text };
                    m.Click += (_, _) => act();
                    items.Add(m);
                }
                Option(asset["companion_audio"] != null ? T("合并为 MP4") : T("原文件"), () => Do(() => QueueAsset()));
                if (kind is "audio" or "video" or "playlist")
                {
                    if (kind is "video" or "playlist")
                        Option(T("提取原声 M4A"), () => Do(() => QueueAsset(new { kind = "original-audio" })));
                    Option(T("导出 MP3"), () => Do(() => QueueAsset(new { kind = "audio" })));
                    if (asset["companion_audio"] == null)
                        Option(T("只留这一段"), () => OpenClip(asset));
                }
                save.Flyout = new MenuFlyout { ItemsSource = items };
                Grid row;
                if (kind is "video" or "playlist")
                {
                    var preview = Button(T("预览"), () => Do(() => ShowMediaPreview(title,
                        seconds => core.Call("preview", new { asset, local, start = seconds, opening = true }),
                        "release_preview")), "flat");
                    SetGlyph(preview, "preview", T("预览"));
                    preview.Height = preview.Width = 40;
                    ToolTip.SetTip(preview, T("下载前查看视频画面"));
                    row = Columns("*,Auto,Auto", check, preview, save);
                }
                else
                    row = Columns("*,Auto", check, save);
                row.ColumnSpacing = 6;
                row.Margin = new Thickness(0, 1);
                if (assetRows.Children.Count > 0)
                {
                    var line = Divider();
                    line.VerticalAlignment = VerticalAlignment.Top;
                    line.Margin = new Thickness(6, -2, 6, 0);
                    Grid.SetColumnSpan(line, row.ColumnDefinitions.Count);
                    row.Children.Add(line);
                }
                row.SizeChanged += (_, e) =>
                {
                    compact = e.NewSize.Width < 490;
                    if (save.IsEnabled)
                        save.Content = compact ? smallSave : saveLabel;
                    mark.IsVisible = e.NewSize.Width >= 405;
                    caption.ColumnSpacing = mark.IsVisible ? 12 : 0;
                    name.MaxLines = compact ? 2 : 1;
                    name.TextWrapping = compact ? TextWrapping.Wrap : TextWrapping.NoWrap;
                };
                assetRows.Children.Add(row);
            }
            if (indices.Length > visibleLimit)
                assetRows.Children.Add(Button(T("再显示 {0} 项", Math.Min(60, indices.Length - visibleLimit)), () =>
                {
                    var firstNew = visibleLimit;
                    visibleLimit += 60;
                    Refresh(firstNew);
                }));
            UpdateFormatLabels();
            if (revealFrom >= 0)
                RevealRows(assetRows, revealFrom);
        }
        foreach (var (key, name) in new[] { ("all", T("全部")), ("video", T("视频")), ("audio", T("音频")), ("image", T("图片")), ("file", T("文件")) })
        {
            var b = Button(name, () => { if (category == key) return; category = key; visibleLimit = 60; Refresh(0); }, "choice");
            b.MinWidth = Language == DefaultLanguage ? 64 : 56;
            filterButtons[key] = b;
            filters.Children.Add(b);
        }
        all.Click += (_, _) => { var indices = Visible().ToArray(); var remove = indices.All(chosen.Contains); foreach (var i in indices) { if (remove) chosen.Remove(i); else chosen.Add(i); } SyncChecks(); };
        assetRows = Stack(0);
        Refresh();
        var commands = Columns("Auto,*,Auto", selectMenu, new Border(), selectedButton);
        var menuLabel = selectMenu.Content;
        var menuIcon = Row(6, Icon("checklist"), Icon("chevron", Teal, 13));
        ToolTip.SetTip(selectMenu, T("选择范围"));
        commands.SizeChanged += (_, e) => selectMenu.Content =
            e.NewSize.Width < 480 && Language != DefaultLanguage ? menuIcon : menuLabel;
        var tray = Card(commands, 9);
        FitHeight(pageContent, compact =>
        {
            intro.IsVisible = rule.IsVisible = !compact;
            heading.MaxLines = compact ? 1 : 2;
            surface.Padding = compact ? new Thickness(14, 9, 14, 8) : new Thickness(18, 16, 18, 12);
            sheet.Spacing = compact ? 6 : 10;
            tray.Padding = new Thickness(compact ? 6 : 9);
        });
        tray.CornerRadius = new CornerRadius(16);
        tray.BoxShadow = BoxShadows.Parse("0 -5 15 0 #0D264C40, inset 0 1 1 0 #FFFFFFFF");
        SelectionTray.Content = tray;
        SelectionTray.IsVisible = !LiveHost.IsVisible;
        // Keep the primary action at its final hit position from the first frame.
        Reveal(SelectionTray, 0);
        if (visualCapture == null)
        {
            sheet.Children.Add(filterStrip);
            if (IsLiveMaterials)
                sheet.Children.Add(BuildVisualFormats(assets));
            sheet.Children.Add(assetRows);
            return pageContent;
        }
        var list = Stack(10, filterStrip, assetRows);
        var (preview, saveCrop) = BuildVisualPreview();
        var videoChoices = BuildVisualFormats(assets);
        var viewSelector = new WrapPanel { ItemSpacing = 1 };
        var picture = Button(T("网页预览"), () => { }, "choice");
        var text = Button(T("素材列表"), () => { }, "choice");
        picture.Click += (_, _) => SwitchView(true);
        text.Click += (_, _) => SwitchView(false);
        viewSelector.Children.Add(picture);
        viewSelector.Children.Add(text);
        void SwitchView(bool showPicture, bool animate = true)
        {
            bool changed = visualMode != showPicture;
            visualMode = showPicture;
            SelectChoice(picture, visualMode);
            SelectChoice(text, !visualMode);
            list.IsVisible = !visualMode;
            preview.IsVisible = visualMode;
            saveCrop.IsVisible = visualMode;
            all.IsVisible = !visualMode;
            if (animate && changed)
                Reveal(visualMode ? preview : list, 8);
        }
        SwitchView(visualMode, false);
        sheet.Children.Add(Actions(SegmentStrip(viewSelector), saveCrop));
        sheet.Children.Add(videoChoices);
        sheet.Children.Add(preview);
        sheet.Children.Add(list);
        return pageContent;
    }
    private void UpdateSelectedButton()
    {
        if (selectedButton == null)
            return;
        int clips = chosen.Count(i => visualFormats.GetValueOrDefault(i) == "clip");
        bool clipsOnly = clips > 0 && clips == chosen.Count;
        if (submitting)
        {
            if (selectedButton.Content is not StackPanel)
                selectedButton.Content = Waiting(T("正在加入…"), true);
        }
        else
        {
            var caption = clipsOnly ? T("设置片段 · {0}", clips) : T("下载所选 · {0}", chosen.Count);
            if (selectedButton.Content is not TextBlock label)
                selectedButton.Content = new TextBlock { Text = caption };
            else if (label.Text != caption)
            {
                label.Text = caption;
                Reveal(label, 2);
            }
        }
        selectedButton.IsEnabled = chosen.Count > 0 && !submitting;
        Avalonia.Automation.AutomationProperties.SetName(selectedButton, clipsOnly ? T("设置片段") : T("下载所选"));
        Avalonia.Automation.AutomationProperties.SetHelpText(selectedButton, submitting ? T("正在加入下载队列") : T("已选择 {0} 项素材", chosen.Count));
    }

    private static (string Url, string Audio) MaterialIdentity(JsonNode? material) =>
        (Str(material, "url"), Str(material, "companion_audio"));

    private int AddDiscoveredMaterials(JsonArray current, JsonArray additional, bool refresh = true)
    {
        var known = new Dictionary<(string Url, string Audio), JsonObject>();
        foreach (var item in current.OfType<JsonObject>())
            known.TryAdd(MaterialIdentity(item), item);
        int changed = 0;
        foreach (var material in additional.OfType<JsonObject>())
        {
            var identity = MaterialIdentity(material);
            if (!known.TryGetValue(identity, out var previous))
            {
                var copy = (JsonObject)material.DeepClone();
                known.Add(identity, copy);
                current.Add(copy);
                changed++;
                continue;
            }
            var oldKind = Str(previous, "kind");
            var newKind = Str(material, "kind");
            if (newKind != oldKind && (oldKind == "file" || newKind == "playlist" || (oldKind == "video" && newKind == "audio")))
            {
                previous["kind"] = newKind;
                changed++;
            }
        }
        if (changed > 0 && refresh && page == 1)
        {
            discovery!["note"] = null;
            clipSlot?.Children.Clear();
            PageHost.Content = BuildAssets();
        }
        return changed;
    }
    private void SyncChecks()
    {
        reflectingChecks = true;
        try
        {
            foreach (var (i, c) in checks)
                c.IsChecked = chosen.Contains(i);
        }
        finally { reflectingChecks = false; }
        UpdateSelectedButton();
        updateVisualFormats?.Invoke();
        UpdateFormatLabels();
        visualSurface?.InvalidateVisual();
    }
    private async Task SubmitSelection()
    {
        if (submitting || discovery?["assets"] is not JsonArray assets)
            return;
        var selected = chosen.Order().Select(i => (index: i, format: visualFormats.GetValueOrDefault(i))).ToArray();
        var clip = selected.Where(i => i.format == "clip").Select(i => i.index).DefaultIfEmpty(-1).First();
        var indices = selected.Where(i => i.format != "clip").ToArray();
        if (indices.Length == 0)
        {
            if (clip >= 0)
                OpenClip(assets[clip]!, clip);
            return;
        }
        submitting = true;
        UpdateSelectedButton();
        var result = discovery;
        var failures = new List<string>();
        var finished = 0;
        using var slots = new SemaphoreSlim(4);
        await Task.WhenAll(indices.Select(async item =>
        {
            await slots.WaitAsync();
            try
            {
                await Download(assets[item.index]!, item.format == "original-audio" ? new { kind = item.format } : null);
                finished++;
                if (discovery == result)
                    chosen.Remove(item.index);
            }
            catch (Exception e) { failures.Add(T("{0}：{1}", Str(assets[item.index], "title"), T(e.Message))); }
            finally { slots.Release(); }
        }));
        submitting = false;
        SyncChecks();
        if (page == 1 && result == discovery)
        {
            Alert(failures.Count > 0 ? T("{0} 项已加入队列，{1} 项失败。{2}", finished, failures.Count, failures[0]) : T("已加入 {0} 项。", finished), failures.Count > 0, finished > 0);
            if (clip >= 0 && chosen.Contains(clip) && visualFormats.GetValueOrDefault(clip) == "clip")
                OpenClip(assets[clip]!, clip);
        }
    }
    private void OpenWeb(string address) => Do(() =>
    {
        var url = new Uri(address);
        if (url.Scheme is "http" or "https")
            Process.Start(new ProcessStartInfo(url.AbsoluteUri) { UseShellExecute = true })?.Dispose();
        return Task.CompletedTask;
    });
    private void ResetPreview()
    {
        previewSequence++;
        previewBitmap?.Dispose();
        previewBitmap = null;
    }
    private void OpenClip(JsonNode asset, int? selectedIndex = null)
    {
        if (clipSlot == null)
            return;
        if (clipPanel != null)
            ReleaseClip();
        int ticket = ++previewSequence;
        var result = discovery;
        var start = new NumericUpDown { Value = 0, Minimum = 0, Maximum = 86400, Increment = .1m, Width = 150, FormatString = "0.##" };
        var end = new NumericUpDown { Value = 20, Minimum = .01m, Maximum = 86400, Increment = .1m, Width = 150, FormatString = "0.##" };
        Avalonia.Automation.AutomationProperties.SetName(start, T("开始（秒）"));
        Avalonia.Automation.AutomationProperties.SetName(end, T("结束（秒）"));
        var audio = new CheckBox { Content = T("只要音频"), IsChecked = Str(asset, "kind") == "audio", Classes = { "surface" } };
        var image = new Image { MaxHeight = 165, HorizontalAlignment = HorizontalAlignment.Left, IsVisible = false };
        var status = Text("", 12, Muted);
        status.IsVisible = false;
        var preview = BusyButton(T("预览起点"), T("正在载入…"), async () =>
        {
            var r = await core.Call("preview", new
            {
                asset,
                local,
                start = start.Value ?? 0
            });
            if (ticket != previewSequence || r == null)
                return;
            var duration = r["duration"]!.GetValue<double>();
            end.Maximum = (decimal)duration;
            start.Maximum = (decimal)duration;
            end.Value = Math.Min(end.Value ?? 20, (decimal)duration);
            status.Text = T("时长 {0:0.##} 秒", duration);
            status.IsVisible = true;
            if (r["frame"]?.ToString() is { } png)
            {
                using var stream = new MemoryStream(Convert.FromBase64String(png));
                var bitmap = new Bitmap(stream);
                image.Source = bitmap;
                image.IsVisible = true;
                previewBitmap?.Dispose();
                previewBitmap = bitmap;
            }
        });
        var audition = Button(T("试听"), () => Do(() => core.Call("audition", new { asset, local, start = start.Value, end = end.Value })));
        var stop = Button(T("停止试听"), () => Do(() => core.Call("audition", new { stop = true })), "flat");
        var save = BusyButton(T("保存片段"), T("正在加入…"), async () =>
        {
            if (start.Value == null || end.Value == null || start.Value >= end.Value)
                throw new IOException(T("结束时间须晚于开始时间"));
            await Download(asset, new
            {
                kind = "clip",
                start = start.Value,
                end = end.Value,
                audio = audio.IsChecked == true
            });
            if (selectedIndex is int index && discovery == result)
            {
                chosen.Remove(index);
                visualFormats.Remove(index);
                SyncChecks();
                if (ticket == previewSequence)
                    ReleaseClip();
                Alert(T("片段已加入下载队列。"), false, true);
            }
        }, "primary");
        var close = Button(T("关闭裁剪"), ReleaseClip, "flat");
        SetGlyph(close, "close", T("关闭裁剪"));
        var range = Actions(Row(9, Text(T("开始（秒）")), start), Row(9, Text(T("结束（秒）")), end), audio);
        clipPanel = Card(Stack(12, Columns("*,Auto", SectionTitle(T("裁剪 · ") + Str(asset, "title"), "crop"), close),
            range, image, status, Divider(), Actions(save, preview, audition, stop)));
        clipSlot.Children.Clear();
        clipSlot.Children.Add(clipPanel);
        clipSlot.IsVisible = true;
        Reveal(clipPanel, 6);
        clipPanel.BringIntoView();
    }
}
