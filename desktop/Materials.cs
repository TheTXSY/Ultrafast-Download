using System.Diagnostics;
using System.Text.Json.Nodes;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Layout;
using Avalonia.Media;
using static Ufd.Desktop.Design;

namespace Ufd.Desktop;

public partial class MainWindow
{
    private int visibleLimit = 60;
    private StackPanel? assetRows;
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
        collectSelection = openBasket = null;
        selectedButton = null;
        updateCollection = null;
        SelectionTray.IsVisible = false;
        SelectionTray.Content = null;
    }
    private Control BuildAssets()
    {
        ClearAssetView();
        if (editor != null) return editor.Root;
        if (viewingBasket) return BuildBasket();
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
            Option(T("查看识别扩展"), () => { patchTab = 4; Navigate(3); });
            Option(T("查找更多素材"), () => Do(() => Inspect(false, true, url.AbsoluteUri)));
            if (url.Host is "youtube.com" or "www.youtube.com" or "youtu.be")
                Option(T("打开 YouTube Studio"), () => OpenWeb("https://studio.youtube.com/"));
            bool youtube = url.Host is "youtu.be" or "youtube.com" || url.Host.EndsWith(".youtube.com", StringComparison.OrdinalIgnoreCase);
            offerInstall = url.Scheme == "https" && Capability("installable") && (!Capability("resolver") || (youtube && !Capability("javascript")));
            if (offerInstall && hasMedia)
                Option(T("扩展站点支持"), () => { settingsSection = 2; Navigate(4); });
            var scan = BusyButton(T("图形化查找素材"), T("正在打开…"), () => OpenLivePage(url), "task");
            var scanText = Row(8, Icon("scan"), Text(T("图形化查找素材"), 14, Teal, true));
            var scanIcon = Icon("scan");
            scan.Content = scanText;
            ToolTip.SetTip(scan, T("图形化查找素材"));
            pageContent.SizeChanged += (_, e) => scan.Content =
                e.NewSize.Width < (Language == DefaultLanguage ? 396 : 555) ? scanIcon : scanText;
            scan.MinHeight = 42;
            tools.Children.Add(scan);
            more.Flyout = new MenuFlyout { ItemsSource = options };
            tools.Children.Add(more);
        }
        var summary = Stack(12, AdaptivePair(origin, tools, Language == DefaultLanguage ? 725 : 905));
        if (Str(discovery, "note") is { Length: > 0 } note)
            summary.Children.Add(Text(T(note), 13, Muted));
        if (offerInstall && !hasMedia)
            pageContent.Children.Add(Card(MediaInstallPanel(retryUrl: source)));
        openBasket = Button(T("素材篮"), () => ShowBasket(true), "surface");
        openBasket.MinHeight = 42;
        ToolTip.SetTip(openBasket, T("素材篮"));
        pageContent.SizeChanged += (_, _) => RefreshBasketControls();
        tools.Children.Insert(0, openBasket);
        RefreshBasketControls();
        if (assets.Count == 0 && visualCapture == null)
        {
            summary.Children.Add(Button(T("查看识别扩展"), () => { patchTab = 4; Navigate(3); }, "surface"));
            summary.Children.Add(Button(T("浏览器配对与解析组件"), () => { settingsSection = 2; Navigate(4); }, "surface"));
            pageContent.Children.Insert(1, Card(summary));
            return pageContent;
        }
        var collectionMenu = new MenuItem { Header = T("智能合集") };
        var collectionPanel = visualCapture == null && assets.Count > 1 ? CollectionOptions(assets, collectionMenu) : null;
        if (collectionPanel != null) summary.Children.Add(collectionPanel);
        var filters = new WrapPanel { ItemSpacing = 1, LineSpacing = 2 };
        var filterStrip = SegmentStrip(filters);
        var search = new TextBox
        {
            PlaceholderText = T("搜索名称、格式或来源"), MaxLength = 140, MinHeight = 38,
            Width = 232, HorizontalAlignment = HorizontalAlignment.Right
        };
        Avalonia.Automation.AutomationProperties.SetName(search, T("搜索素材"));
        var filtering = AdaptivePair(filterStrip, search, Language == DefaultLanguage ? 620 : 715);
        bool ShowSearch(double width) => assets.Count > 3 &&
            (!CompactHeight || width >= (Language == DefaultLanguage ? 620 : 715) || !string.IsNullOrEmpty(search.Text));
        filtering.SizeChanged += (_, e) => search.IsVisible = ShowSearch(e.NewSize.Width);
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
        selectMenu.Flyout = new MenuFlyout { ItemsSource = collectionPanel == null
            ? new[] { all, clear } : new[] { all, collectionMenu, clear } };
        var fromPicture = new HashSet<int>();
        if (visualCapture != null || IsLiveMaterials) fromPicture.UnionWith(chosen);
        Section Group(int i) => fromPicture.Contains(i) ? Section.Selected : Role(assets[i]);
        var sectionHeaders = new List<Control>();
        Action<int>? locatePicture = null;
        string appliedSearch = "";
        string SearchTerm() => search.Text?.Trim() ?? "";
        IEnumerable<int> Visible()
        {
            var term = SearchTerm();
            return Enumerable.Range(0, assets.Count).Where(i =>
                (category == "all" || Str(assets[i], "kind") == category ||
                    (category == "video" && Str(assets[i], "kind") == "playlist")) &&
                MatchesMaterial(assets[i], term));
        }
        void Refresh(int revealFrom = -1)
        {
            appliedSearch = SearchTerm();
            foreach (var (key, b) in filterButtons)
            {
                SelectChoice(b, key == category);
            }
            var indices = Visible().OrderBy(Group).ToArray();
            sectionHeaders.Clear();
            var counts = indices.CountBy(Group).ToDictionary();
            Section? previous = null;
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
                var section = Group(i);
                bool startSection = category is "all" or "file" && counts.Count > 1 && assets.Count > 2 && previous != section;
                previous = section;
                if (startSection)
                {
                    var divider = GroupHeading(section, counts[section]);
                    sectionHeaders.Add(divider);
                    divider.IsVisible = !CompactHeight;
                    assetRows.Children.Add(divider);
                }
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
                var detail = Str(asset["context"], "detail");
                var label = Text((IsSidecar(asset) ? T("字幕") : Str(asset["context"], "role") == "cover" ? T("封面") : kind switch
                {
                    "audio" => T("音频"),
                    "video" => T("视频"),
                    "playlist" => T("流媒体"),
                    "image" => T("图片"),
                    _ => Role(asset) is Section.Files ? T("文件") : SectionName(Role(asset))
                }) +
                    (detail != "" ? "   ·   " + detail : "") +
                    (asset["bytes"] is { } bytes ? "   ·   " + Bytes(bytes.GetValue<double>()) : "") +
                    (asset["companion_audio"] != null ? T("   ·   双轨合并") : ""), 12, Muted);
                label.MaxLines = 1;
                label.TextTrimming = TextTrimming.CharacterEllipsis;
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
                    Option(T("只留这一段"), () => OpenClip(asset));
                }
                if (visualCapture?["regions"] is JsonArray areas && areas.Any(r => r?["index"]?.GetValue<int>() == i))
                    Option(T("在网页中定位"), () => locatePicture?.Invoke(i));
                else if (OperatingSystem.IsWindows() && WebAddress(source) is { } web && WebAddress(Str(asset, "url")) is { } target)
                    Option(T("在网页中定位"), () => Do(() => LocateLive(web, target)));
                Option(T("加入素材篮"), () =>
                {
                    if (StoreMaterial(Snapshot(asset))) { Alert(T("已加入素材篮 · {0}", 1), false); Reveal(openBasket!, 3); }
                    else Alert(T("素材已在篮中，或素材篮已满。"));
                });
                save.Flyout = new MenuFlyout { ItemsSource = items };
                bool document = CanFocusDocument(asset);
                string focusName = document ? "In Focus" : T("预览与剪辑");
                var focus = Button(focusName, () => OpenClip(asset), "flat");
                SetGlyph(focus, document ? "focusStill" : "focus", focusName);
                focus.Height = focus.Width = 40;
                var compactFocus = focus.Content;
                var focusLabel = Row(7, Icon(document ? "focusStill" : "focus", Teal, 18), Text("In Focus", 13, Teal, true));
                Grid row;
                if (kind is "video" or "playlist")
                {
                    var preview = Button(T("预览"), () => Do(() => ShowMediaPreview(title,
                        seconds => core.Call("preview", new { asset, local, start = seconds, opening = true }),
                        "release_preview")), "flat");
                    SetGlyph(preview, "preview", T("预览"));
                    preview.Height = preview.Width = 40;
                    ToolTip.SetTip(preview, T("下载前查看视频画面"));
                    row = Columns("*,Auto,Auto,Auto", check, preview, focus, save);
                }
                else if (kind == "audio" || IsSidecar(asset))
                    row = Columns("*,Auto,Auto", check, focus, save);
                else if (CanSample(asset))
                {
                    var sample = Button(T("素材预览"), () => Do(() => PreviewAsset(Snapshot(asset))), "flat");
                    SetGlyph(sample, "preview", T("素材预览"));
                    sample.Width = sample.Height = 40;
                    row = document ? Columns("*,Auto,Auto,Auto", check, sample, focus, save)
                        : Columns("*,Auto,Auto", check, sample, save);
                }
                else if (document)
                    row = Columns("*,Auto,Auto", check, focus, save);
                else
                    row = Columns("*,Auto", check, save);
                row.ColumnSpacing = 6;
                row.Margin = new Thickness(0, 1);
                if (!startSection && assetRows.Children.Count > 0)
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
                    if (focus.Parent != null)
                    {
                        bool wide = e.NewSize.Width >= 660;
                        focus.Width = wide ? 108 : 40;
                        focus.Content = wide ? focusLabel : compactFocus;
                        focus.Classes.Set("task", wide);
                        focus.Classes.Set("glyph", !wide);
                        focus.Classes.Set("flat", !wide);
                    }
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
        var ownRows = assetRows;
        int lookup = 0;
        search.TextChanged += async (_, _) =>
        {
            var ticket = ++lookup;
            if (SearchTerm() == appliedSearch) return;
            await Task.Delay(110);
            // A picker return, category change or paging action may already
            // have refreshed this term. Keep the focused rows attached.
            if (lookup != ticket || !ReferenceEquals(assetRows, ownRows) || closing ||
                appliedSearch == SearchTerm()) return;
            visibleLimit = 60;
            Refresh();
        };
        Refresh();
        collectSelection = Button(T("加入素材篮"), CollectSelection, "task");
        collectSelection.MinHeight = 42;
        ToolTip.SetTip(collectSelection, T("加入素材篮"));
        RefreshBasketControls();
        var commands = Columns("Auto,*,Auto,Auto", selectMenu, new Border(), collectSelection, selectedButton);
        commands.ColumnSpacing = 6;
        var menuLabel = selectMenu.Content;
        var menuIcon = Row(6, Icon("checklist"), Icon("chevron", Teal, 13));
        ToolTip.SetTip(selectMenu, T("选择范围"));
        var collect = collectSelection;
        commands.SizeChanged += (_, e) =>
        {
            bool narrow = e.NewSize.Width < (Language == DefaultLanguage ? 480 : 655);
            selectMenu.Content = narrow ? menuIcon : menuLabel;
            collect.Content = narrow ? Icon("tray") : T("加入素材篮");
        };
        var tray = Card(commands, 9);
        FitHeight(pageContent, compact =>
        {
            search.IsVisible = ShowSearch(filtering.Bounds.Width);
            intro.IsVisible = rule.IsVisible = !compact;
            if (collectionPanel != null) collectionPanel.IsVisible = !compact || saveCollection;
            foreach (var divider in sectionHeaders) divider.IsVisible = !compact;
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
            sheet.Children.Add(filtering);
            if (IsLiveMaterials)
                sheet.Children.Add(BuildVisualFormats(assets));
            sheet.Children.Add(assetRows);
            return pageContent;
        }
        var list = Stack(10, filtering, assetRows);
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
            {
                if (!showPicture)
                {
                    fromPicture.Clear();
                    fromPicture.UnionWith(chosen);
                    category = "all";
                    if (!string.IsNullOrEmpty(search.Text)) search.Text = "";
                    Refresh();
                    if (chosen.Count != 0) FocusRow(chosen.Min());
                }
                Reveal(visualMode ? preview : list, 8);
            }
        }
        locatePicture = index =>
        {
            SwitchView(true);
            visualSurface?.Locate(index);
        };
        SwitchView(visualMode, false);
        sheet.Children.Add(Actions(SegmentStrip(viewSelector), saveCrop));
        sheet.Children.Add(videoChoices);
        sheet.Children.Add(preview);
        sheet.Children.Add(list);
        return pageContent;
    }
    private void UpdateSelectedButton()
    {
        RefreshBasketControls();
        updateCollection?.Invoke();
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
            if (editor == null && !viewingBasket) PageHost.Content = BuildAssets();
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
        bool smart = saveCollection && updateCollection != null;
        string? folder = smart ? collectionName : null;
        bool numbered = smart && numberCollection;
        if (smart && string.IsNullOrWhiteSpace(folder)) { Alert(T("请填写合集文件夹")); return; }
        var origin = WebAddress(source)?.AbsoluteUri;
        int skipped = 0;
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
                var response = await Download(assets[item.index]!, item.format == "original-audio" ? new { kind = item.format } : null,
                    origin, collection: folder, smart: smart, ordinal: numbered ? item.index + 1 : null);
                if (response?["skipped"]?.GetValue<bool>() == true) skipped++;
                else finished++;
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
            if (smart)
                Alert(T("已加入 {0} 项，已校验跳过 {1} 项，失败 {2} 项。", finished, skipped, failures.Count) +
                    (failures.Count > 0 ? " " + failures[0] : ""), failures.Count > 0, finished + skipped > 0);
            else Alert(failures.Count > 0 ? T("{0} 项已加入队列，{1} 项失败。{2}", finished, failures.Count, failures[0]) : T("已加入 {0} 项。", finished), failures.Count > 0, finished > 0);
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
}
