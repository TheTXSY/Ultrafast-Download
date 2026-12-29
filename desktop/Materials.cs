using System.Diagnostics;
using System.Text.Json.Nodes;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.Templates;
using Avalonia.Layout;
using Avalonia.Input;
using Avalonia.Interactivity;
using Avalonia.Media;
using static Ufd.Desktop.Design;

namespace Ufd.Desktop;

public partial class MainWindow
{
    private Action<int>? revealMaterial;
    private TextBox? materialSearch;
    private string assetSearch = "";
    private Action? refreshSelectedRows;
    private StackPanel? assetRows;
    private readonly Dictionary<int, CheckBox> checks = [];
    private readonly Dictionary<int, (TextBlock Label, string? Base)> formatLabels = [];
    private bool submitting, reflectingChecks;
    // The window-level scroll presenter lives beyond any one asset page.
    // Unregister realized presenters while they are still in the visual tree.
    private void ClearRows()
    {
        if (assetRows == null) return;
        foreach (var list in assetRows.Children.OfType<ItemsControl>())
        {
            foreach (var presenter in list.GetRealizedContainers())
                Scroll.UnregisterAnchorCandidate(presenter);
            list.ItemsSource = null;
        }
        assetRows.Children.Clear();
        checks.Clear();
        formatLabels.Clear();
        revealMaterial = null;
    }

    private void ClearAssetView()
    {
        // The model keeps the selection across tabs. Detached controls and their
        // callbacks should not retain thousands of material rows in the background.
        visualSurface = null;
        updateVisualFormats = null;
        ClearRows();
        assetRows = null;
        materialSearch = null;
        collectSelection = openBasket = null;
        selectedButton = null;
        selectedSize = null;
        updateCollection = null;
        refreshSelectedRows = null;
        SelectionTray.IsVisible = false;
        SelectionTray.Content = null;
    }
    internal sealed class MaterialMenu : MenuFlyout
    {
        private readonly Func<IEnumerable<MenuItem>> options;
        public MaterialMenu(Func<IEnumerable<MenuItem>> options)
        {
            this.options = options;
            Opening += (_, _) => Prepare();
        }
        internal void Prepare() => ItemsSource ??= options();
    }

    private sealed record MaterialBand(int Start, int End);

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
            var workspace = Button(T("素材篮") + "  ·  " + T("工作空间"), () => ShowBasket(true), "flat");
            workspace.HorizontalAlignment = HorizontalAlignment.Center;
            var empty = Stack(8, new EmptyMark(true), title, hint, start, workspace);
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
        var mode = Button("", () => { }, "flat");
        mode.Height = mode.Width = 40;
        mode.IsVisible = assets.Count != 0;
        var collection = Button(T("智能合集"), () => { }, "choice");
        collection.Content = Row(6, Icon("assets", Teal, 16), Text(T("智能合集"), 13, Teal, true));
        collection.MinHeight = 40;
        collection.IsVisible = false;
        var summary = Stack(12, AdaptivePair(Columns("*,Auto", origin, Row(4, collection, mode)), tools,
            Language == DefaultLanguage ? 750 : 955, minFirstWidth: 280));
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
        var collectionPanel = visualCapture == null && assets.Count > 1 ? CollectionOptions(assets, collectionMenu, collection) : null;
        if (collectionPanel != null) summary.Children.Add(collectionPanel);
        var filters = new WrapPanel { ItemSpacing = 1, LineSpacing = 2 };
        var filterStrip = SegmentStrip(filters);
        var magnifier = Icon("search", Muted, 16);
        magnifier.Margin = new Thickness(12, 0, 0, 0);
        var search = materialSearch = new TextBox
        {
            Text = assetSearch, PlaceholderText = T("搜索名称、格式或来源"), MaxLength = 140, MinHeight = 38,
            Width = 238, InnerLeftContent = magnifier, HorizontalAlignment = HorizontalAlignment.Right
        };
        Avalonia.Automation.AutomationProperties.SetName(search, T("搜索素材"));
        ToolTip.SetTip(search, T("搜索素材") + (OperatingSystem.IsMacOS() ? "  ⌘F" : "  Ctrl+F"));
        var filtering = AdaptivePair(filterStrip, search, Language == DefaultLanguage ? 620 : 715);
        var originLabel = sourceLine.Text;
        bool ShowSearch(double width) => (assets.Count > 3 || !string.IsNullOrEmpty(search.Text)) &&
            (!CompactHeight || width >= (Language == DefaultLanguage ? 620 : 715) || !string.IsNullOrEmpty(search.Text));
        filtering.SizeChanged += (_, e) =>
        {
            var width = e.NewSize.Width;
            collection.IsVisible = collectionPanel != null && !CompactHeight && width >= 355;
            search.IsVisible = search.IsFocused || ShowSearch(width);
            search.Width = width < (Language == DefaultLanguage ? 620 : 715) ? double.NaN : 238;
            search.HorizontalAlignment = double.IsNaN(search.Width) ? HorizontalAlignment.Stretch : HorizontalAlignment.Right;
            // Keep all six filters in reach at minimum width, including longer translations.
            bool tight = width < 490;
            foreach (var tab in filters.Children.OfType<Button>())
            {
                tab.Padding = new Thickness(tight ? 5 : 12, 6);
                tab.MinWidth = tight ? 44 : Language == DefaultLanguage ? 54 : 50;
            }
        };
        var rule = Divider();
        var sheet = Stack(10, summary, rule);
        if (materialErrors.Count > 0)
        {
            var retry = Button(T("仅重试失败项"), () => Do(() => SubmitSelection(true)), "task");
            sheet.Children.Add(AdaptivePair(Text(T("{0} 项未加入队列",materialErrors.Count), 13, Muted),retry,420));
        }
        var surface = Card(sheet);
        pageContent.Children.Add(surface);
        var filterButtons = new Dictionary<string, Button>();
        var all = new MenuItem { Header = T("全选或取消当前分类") };
        selectedSize = Text("", 12, Muted);
        selectedSize.MaxLines = 1;
        selectedSize.TextTrimming = TextTrimming.CharacterEllipsis;
        selectedButton = Button(T("下载所选"), () => Do(() => SubmitSelection()), "primary");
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
        var roles = assets.Select(Role).ToArray();
        Section Group(int i) => fromPicture.Contains(i) ? Section.Selected : roles[i];
        var attached = Enumerable.Range(0, assets.Count).Where(i =>
                PlayerOf(assets[i]).Length != 0 && Str(assets[i]?["context"], "role") is "cover" or "subtitles" or "audio")
            .GroupBy(i => PlayerOf(assets[i])).ToDictionary(g => g.Key, g => g.ToArray());
        var covers = assets.OfType<JsonObject>().Where(a => Str(a["context"],"role") == "cover" && PlayerOf(a).Length != 0)
            .GroupBy(PlayerOf).Where(g => g.Count() == 1).ToDictionary(g => g.Key, g => g.First());
        var sectionHeaders = new List<Control>();
        Action<int>? locatePicture = null;
        string appliedSearch = "";
        string SearchTerm() => search.Text?.Trim() ?? "";
        IEnumerable<int> Visible()
        {
            var term = SearchTerm();
            return Enumerable.Range(0, assets.Count).Where(i =>
                (category == "all" || (category == "selected" && chosen.Contains(i)) || Str(assets[i], "kind") == category ||
                    (category == "video" && Str(assets[i], "kind") == "playlist")) &&
                MatchesMaterial(assets[i], term));
        }
        int anchor = -1;
        void Refresh(bool animate = false)
        {
            SetGlyph(mode, gallery ? "lines" : "tiles", gallery ? T("列表视图") : T("缩略图视图"));
            appliedSearch = SearchTerm();
            foreach (var (key, b) in filterButtons)
            {
                SelectChoice(b, key == category);
            }
            var indices = OrderedMaterials(assets, Visible(), i => (int)Group(i));
            sourceLine.Text = appliedSearch.Length == 0 && category == "all"
                ? originLabel : originLabel + "   ·   " + T("匹配 {0} 项", indices.Length);
            if (!indices.Contains(anchor)) anchor = -1;
            var visiblePictures = new Dictionary<JsonNode, VisiblePicture>();
            var players = indices.Where(i => Str(assets[i], "kind") is "video" or "playlist")
                .GroupBy(i => PlayerOf(assets[i])).Where(g => g.Key.Length != 0 && (g.Count() > 1 || attached.ContainsKey(g.Key)))
                .ToDictionary(g => g.First(), g => g.Count());
            ClearRows();
            if (assetRows == null) return;
            sectionHeaders.Clear();
            var counts = indices.CountBy(Group).ToDictionary();
            if (indices.Length == 0)
            {
                var noMatches = Text(T(category == "selected" && chosen.Count == 0 ? "还没有勾选素材" : "当前分类没有素材"), 14, Muted);
                noMatches.TextAlignment = TextAlignment.Center;
                noMatches.Margin = new Thickness(0, 28);
                assetRows.Children.Add(noMatches);
            }
            // Create only the rows in the scroll viewport. A band contains one
            // list entry or a full gallery line. Headers travel with its first item.
            bool sections = category is "all" or "file" && counts.Count > 1 && assets.Count > 2;
            bool StartsSection(int pos) => sections && (pos == 0 || Group(indices[pos - 1]) != Group(indices[pos]));
            int columns = 1;
            var bands = new List<MaterialBand>();
            int Destination(int pos, Key key)
            {
                if (key == Key.Home) return 0;
                if (key == Key.End) return indices.Length - 1;
                if (columns == 1 || key is Key.Left or Key.Right)
                    return pos + (key is Key.Up or Key.Left ? -1 : 1);
                var line = bands.FindIndex(b => pos < b.End);
                if (line < 0) return -1;
                var next = line + (key == Key.Up ? -1 : 1);
                if ((uint)next >= bands.Count) return -1;
                return Math.Min(bands[next].End - 1, bands[next].Start + pos - bands[line].Start);
            }
            int nextIntro = 0;
            void Enter(Control item, int index)
            {
                if (!animate || reduceMotion || index != nextIntro || index >= 5) return;
                nextIntro++;
                item.AttachedToVisualTree += (_, _) => Reveal(item, 5, .012 * index);
            }
            Control Band(int start, int end)
            {
                var rows = Stack(0);
                Grid? tiles = null;
                for (var pos = start; pos < end; ++pos)
                {
                    int i = indices[pos];
                    var asset = assets[i]!;
                    var kind = Str(asset, "kind");
                    var section = Group(i);
                    bool startSection = StartsSection(pos);
                    if (startSection && !(section == Section.Main && players.GetValueOrDefault(i) == counts[section]))
                    {
                        var divider = GroupHeading(section, counts[section]);
                        divider.AttachedToVisualTree += (_, _) => sectionHeaders.Add(divider);
                        divider.DetachedFromVisualTree += (_, _) => sectionHeaders.Remove(divider);
                        divider.IsVisible = !CompactHeight;
                        rows.Children.Add(divider);
                    }
                    if (players.TryGetValue(i, out int variants))
                    {
                        var linked = attached.GetValueOrDefault(PlayerOf(asset)) ?? [];
                        var band = Text(variants > 1 ? T("同一播放器 · {0} 个版本", variants) : SectionName(section), 13, Teal, true);
                        var companions = Button(T("选择配套文件"), () => { chosen.UnionWith(linked); SyncChecks(); }, "flat");
                        companions.IsVisible = linked.Length > 0;
                        var options = Columns("*,Auto", band, companions);
                        options.Margin = new Thickness(6, 5);
                        rows.Children.Add(options);
                    }
                    var title = Str(asset, "title");
                    materialErrors.TryGetValue(i, out var reason);
                    var check = new CheckBox { IsChecked = chosen.Contains(i), Classes = { "surface", "asset" } };
                    Avalonia.Automation.AutomationProperties.SetName(check, title);
                    bool extend = false;
                    check.AddHandler(InputElement.PointerPressedEvent, (_, e) =>
                        extend = e.KeyModifiers.HasFlag(KeyModifiers.Shift), RoutingStrategies.Tunnel);
                    check.KeyDown += (_, e) =>
                    {
                        extend = e.KeyModifiers.HasFlag(KeyModifiers.Shift);
                        if (e.Key == Key.A && e.KeyModifiers.HasFlag(OperatingSystem.IsMacOS() ? KeyModifiers.Meta : KeyModifiers.Control))
                        {
                            chosen.UnionWith(indices);
                            SyncChecks();
                            e.Handled = true;
                            return;
                        }
                        if (e.Key is not (Key.Up or Key.Down or Key.Left or Key.Right or Key.Home or Key.End)) return;
                        int dest = Destination(Array.IndexOf(indices, i), e.Key);
                        if (dest < 0 || dest >= indices.Length) return;
                        if (extend)
                        {
                            if (anchor < 0) anchor = i;
                            AddRange(indices, anchor, indices[dest]);
                            SyncChecks();
                        }
                        else anchor = indices[dest];
                        FocusRow(indices[dest]);
                        e.Handled = true;
                    };
                    check.IsCheckedChanged += (_, _) =>
                    {
                        if (reflectingChecks)
                            return;
                        bool marked = check.IsChecked == true;
                        if (extend && anchor >= 0)
                        {
                            extend = false;
                            AddRange(indices, anchor, i);
                            SyncChecks();
                            return;
                        }
                        anchor = i;
                        if (marked) chosen.Add(i); else chosen.Remove(i);
                        UpdateSelectedButton();
                        updateVisualFormats?.Invoke();
                        UpdateFormatLabels();
                        visualSurface?.InvalidateVisual();
                    };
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
                    var originalLabel = label.Text;
                    check.AttachedToVisualTree += (_, _) =>
                    {
                        checks[i] = check;
                        if (visualCapture != null || IsLiveMaterials)
                        {
                            formatLabels[i] = (label, originalLabel);
                            UpdateFormatLabels();
                        }
                    };
                    check.DetachedFromVisualTree += (_, _) =>
                    {
                        if (checks.GetValueOrDefault(i) != check) return;
                        checks.Remove(i);
                        formatLabels.Remove(i);
                    };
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
                    JsonNode? picture = kind == "image" ? asset : covers.GetValueOrDefault(PlayerOf(asset));
                    if (picture != null) BindPicture(mark, check, picture, gallery, visiblePictures);
                    var caption = gallery ? new Grid() : Columns("Auto,*", mark, Stack(3, name, label));
                    caption.IsHitTestVisible = false;
                    if (!gallery) check.Content = caption;
                    async Task QueueAsset(object? action = null)
                    {
                        save.IsEnabled = false;
                        save.Content = Waiting(T("加入中…"));
                        try
                        {
                            var itemOrigin = WebAddress(source)?.AbsoluteUri;
                            var input = Expired(asset) ? Renewed(asset, await RefreshExpired(itemOrigin)) : asset;
                            await Download(input, action, itemOrigin);
                            save.Content = T("已加入");
                            await Task.Delay(750);
                        }
                        finally { save.Content = compact ? smallSave : saveLabel; save.IsEnabled = true; }
                    }
                    IEnumerable<MenuItem> Options()
                    {
                        var items = new List<MenuItem>();
                        void Option(string text, Action act)
                        {
                            var m = new MenuItem { Header = text };
                            m.Click += (_, _) => act();
                            items.Add(m);
                        }
                        if (kind == "file" && asset["sha256"] == null &&
                            WebAddress(Str(asset, "url")) is { } archive &&
                            Path.GetExtension(archive.AbsolutePath).ToLowerInvariant() is ".zip" or ".cbz")
                            Option(T("按需读取 ZIP"), () => Do(() => BrowseZip(asset)));
                        Option(asset["companion_audio"] != null ? T("合并为 MP4") : T("原文件"), () => Do(() => QueueAsset()));
                        if (kind is "audio" or "video" or "playlist")
                        {
                            if (kind is "video" or "playlist")
                                Option(T("提取原声 M4A"), () => Do(() => QueueAsset(new { kind = "original-audio" })));
                            Option(T("导出 MP3"), () => Do(async () =>
                            {
                                if (!Capability("processing"))
                                {
                                    Alert(T("导出 MP3 需要转码组件，请先安装。"));
                                    return;
                                }
                                await QueueAsset(new { kind = "audio" });
                            }));
                            if (!Capability("processing") && Capability("installable"))
                                Option(T("安装转码组件"), () => Do(() => InstallMedia("processing", null)));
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
                        return items;
                    }
                    save.Flyout = new MaterialMenu(Options);
                    bool document = CanFocusDocument(asset);
                    string focusName = document ? "In Focus" : T("预览与剪辑");
                    var focus = Button(focusName, () => OpenClip(asset), "flat");
                    SetGlyph(focus, document ? "focusStill" : "focus", focusName);
                    focus.Height = focus.Width = 40;
                    var compactFocus = focus.Content;
                    var focusLabel = Row(7, Icon(document ? "focusStill" : "focus", Teal, 18), Text("In Focus", 13, Teal, true));
                    Button[] buttons;
                    if (kind is "video" or "playlist")
                    {
                        var preview = Button(T("预览"), () => Do(() => ShowMediaPreview(title,
                            seconds => core.Call("preview", new { asset, local, start = seconds, opening = true }),
                            "release_preview")), "flat");
                        SetGlyph(preview, "preview", T("预览"));
                        preview.Height = preview.Width = 40;
                        ToolTip.SetTip(preview, T("下载前查看视频画面"));
                        buttons = [preview, focus, save];
                    }
                    else if (kind == "audio" || IsSidecar(asset))
                        buttons = [focus, save];
                    else if (CanSample(asset))
                    {
                        var sample = Button(T("素材预览"), () => Do(() => PreviewAsset(Snapshot(asset))), "flat");
                        SetGlyph(sample, "preview", T("素材预览"));
                        sample.Width = sample.Height = 40;
                        buttons = document ? [sample, focus, save] : [sample, save];
                    }
                    else if (document)
                        buttons = [focus, save];
                    else
                        buttons = [save];
                    if (gallery)
                    {
                        if (tiles == null)
                        {
                            tiles = new Grid
                            {
                                ColumnDefinitions = new ColumnDefinitions(string.Join(",", Enumerable.Repeat("*", Math.Min(columns, Math.Max(2, end-start))))),
                                ColumnSpacing = 10, Margin = new Thickness(0, 0, 0, 10)
                            };
                            rows.Children.Add(tiles);
                        }
                        mark.Width = double.NaN;
                        mark.Height = 112;
                        mark.HorizontalAlignment = HorizontalAlignment.Stretch;
                        mark.CornerRadius = new CornerRadius(10);
                        check.Content = Stack(5, mark, name, label);
                        check.HorizontalContentAlignment = HorizontalAlignment.Stretch;
                        check.MinHeight = 174;
                        check.Padding = new Thickness(6);
                        focus.Content = compactFocus;
                        save.Content = smallSave;
                        compact = true;
                        var actions = Row(6, buttons);
                        actions.HorizontalAlignment = HorizontalAlignment.Right;
                        var body = Stack(4, check, actions);
                        if (reason != null) body.Children.Add(Failure(reason,source));
                        var tile = Card(body, 8);
                        tile.CornerRadius = new CornerRadius(14);
                        Enter(tile, pos);
                        Grid.SetColumn(tile, pos - start);
                        tiles.Children.Add(tile);
                        continue;
                    }
                    var row = Columns(buttons.Length switch { 1 => "*,Auto", 2 => "*,Auto,Auto", _ => "*,Auto,Auto,Auto" }, [check, ..buttons]);
                    row.ColumnSpacing = 6;
                    row.Margin = new Thickness(0, 1);
                    if (!startSection && pos > 0 && rows.Children.Count == 0)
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
                    Enter(row, pos);
                    rows.Children.Add(row);
                    if (reason != null) rows.Children.Add(Failure(reason,source));
                }
                return rows;
            }
            if (indices.Length == 0) return;
            var view = new ItemsControl
            {
                ItemsPanel = new FuncTemplate<Panel?>(() => new VirtualizingStackPanel { CacheLength = .55 }),
                ItemTemplate = new FuncDataTemplate<MaterialBand>((band, _) => band == null ? null : Band(band.Start, band.End))
            };
            void LayoutBands(int width)
            {
                columns = width;
                if (view.ItemsSource != null)
                    foreach (var presenter in view.GetRealizedContainers()) Scroll.UnregisterAnchorCandidate(presenter);
                bands = new List<MaterialBand>();
                for (int start = 0; start < indices.Length;)
                {
                    int end = start + 1;
                    while (end < indices.Length && end - start < columns &&
                           !StartsSection(end) && !players.ContainsKey(indices[end])) end++;
                    bands.Add(new(start, end));
                    start = end;
                }
                view.ItemsSource = bands;
                revealMaterial = index =>
                {
                    var offset = Array.IndexOf(indices, index);
                    if (offset >= 0) view.ScrollIntoView(bands.FindIndex(band => band.End > offset));
                };
            }
            int ColumnsAt(double width) => gallery ? Math.Clamp((int)((width + 10) / 268), 1, 4) : 1;
            LayoutBands(ColumnsAt(assetRows.Bounds.Width > 0 ? assetRows.Bounds.Width : Bounds.Width - 100));
            if (gallery)
            {
                view.SizeChanged += (_, e) =>
                {
                    var next = ColumnsAt(e.NewSize.Width);
                    if (columns != next && view.Parent == assetRows && assetRows != null) LayoutBands(next);
                };
            }
            assetRows.Children.Add(view);
        }
        foreach (var (key, name) in new[] { ("all", T("全部")), ("video", T("视频")), ("audio", T("音频")), ("image", T("图片")), ("file", T("文件")), ("selected", T("已选")) })
        {
            var b = Button(name, () =>
            {
                if (category == key) return;
                category = key;
                if (key == "selected") search.Text = assetSearch = "";
                Refresh(animate: true);
            }, "choice");
            filterButtons[key] = b;
            filters.Children.Add(b);
        }
        mode.Click += (_, _) => { gallery = !gallery; Refresh(animate: true); };
        all.Click += (_, _) => { var indices = Visible().ToArray(); var remove = indices.All(chosen.Contains); foreach (var i in indices) { if (remove) chosen.Remove(i); else chosen.Add(i); } SyncChecks(); };
        assetRows = Stack(0);
        var ownRows = assetRows;
        bool pendingReview = false;
        refreshSelectedRows = () =>
        {
            if (category != "selected" || pendingReview) return;
            pendingReview = true;
            Avalonia.Threading.Dispatcher.UIThread.Post(() =>
            {
                pendingReview = false;
                if (category == "selected" && ReferenceEquals(ownRows, assetRows) && !closing) Refresh();
            });
        };
        int lookup = 0;
        search.TextChanged += async (_, _) =>
        {
            if (!ReferenceEquals(assetRows, ownRows)) return;
            assetSearch = search.Text ?? "";
            var ticket = ++lookup;
            if (SearchTerm() == appliedSearch) return;
            await Task.Delay(110);
            // A picker return, category change or paging action may already
            // have refreshed this term. Keep the focused rows attached.
            if (lookup != ticket || !ReferenceEquals(assetRows, ownRows) || closing ||
                appliedSearch == SearchTerm()) return;
            Refresh();
        };
        Refresh();
        collectSelection = Button(T("加入素材篮"), CollectSelection, "task");
        collectSelection.MinHeight = 42;
        ToolTip.SetTip(collectSelection, T("加入素材篮"));
        RefreshBasketControls();
        var top = Button("", () => { Scroll.Offset = default; mode.Focus(); }, "flat");
        SetGlyph(top, "top", T("返回顶部"));
        top.Width = top.Height = 40;
        top.IsVisible = false;
        void TrackScroll(object? _, ScrollChangedEventArgs e)
        {
            bool show = Scroll.Offset.Y > Scroll.Viewport.Height && SelectionTray.Bounds.Width >= 640;
            if (show && !top.IsVisible) { top.IsVisible = true; Reveal(top, 3); }
            else top.IsVisible = show;
        }
        top.AttachedToVisualTree += (_, _) => Scroll.ScrollChanged += TrackScroll;
        top.DetachedFromVisualTree += (_, _) => Scroll.ScrollChanged -= TrackScroll;
        var commands = Columns("Auto,*,Auto,Auto,Auto", selectMenu, selectedSize, top, collectSelection, selectedButton);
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
            collection.IsVisible = collectionPanel != null && !compact && pageContent.Bounds.Width >= 390;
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
        refreshSelectedRows?.Invoke();
        if (selectedButton == null)
            return;
        if (selectedSize != null && discovery?["assets"] is JsonArray assets)
        {
            selectedSize.Text = KnownSize(assets, chosen, visualFormats);
            ToolTip.SetTip(selectedButton, selectedSize.Text);
        }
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
    private async Task SubmitSelection(bool failedOnly = false)
    {
        if (submitting || discovery?["assets"] is not JsonArray assets)
            return;
        var selected = chosen.Where(i => !failedOnly || materialErrors.ContainsKey(i)).Order().Select(i => (index: i, format: visualFormats.GetValueOrDefault(i))).ToArray();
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
        bool hadErrors = materialErrors.Count > 0;
        var expired = indices.Where(x => Expired(assets[x.index]!)).Select(x => x.index).ToHashSet();
        JsonArray fresh = [];
        Dictionary<int,int> matches = [];
        string? refreshError = null;
        if (expired.Count > 0)
        {
            try
            {
                fresh = await RefreshExpired(origin);
                matches = MatchMaterials(assets,fresh);
            }
            catch (Exception ex) { refreshError = EngineMessage(ex.Message); }
        }
        using var slots = new SemaphoreSlim(4);
        await Task.WhenAll(indices.Select(async item =>
        {
            await slots.WaitAsync();
            try
            {
                var input = assets[item.index]!;
                if (expired.Contains(item.index))
                {
                    if (!matches.TryGetValue(item.index, out int j) || fresh[j] == null || Expired(fresh[j]!))
                        throw new IOException(refreshError ?? T("链接已过期，请返回原网页重新选择。"));
                    input = fresh[j]!;
                }
                var response = await Download(input, item.format == "original-audio" ? new { kind = item.format } : null,
                    origin, collection: folder, smart: smart, ordinal: numbered ? item.index + 1 : null);
                if (response?["skipped"]?.GetValue<bool>() == true) skipped++;
                else finished++;
                if (discovery == result)
                {
                    materialErrors.Remove(item.index);
                    chosen.Remove(item.index);
                }
            }
            catch (Exception e)
            {
                var message = EngineMessage(e.Message);
                if (discovery == result) materialErrors[item.index] = message;
                failures.Add(T("{0}：{1}", Str(assets[item.index], "title"), message));
            }
            finally { slots.Release(); }
        }));
        submitting = false;
        SyncChecks();
        if (page == 1 && result == discovery)
        {
            QueueFlight(selectedButton, finished);
            if ((hadErrors || failures.Count > 0) && !viewingBasket && editor == null && !LiveHost.IsVisible)
            {
                if (failures.Count > 0) { category = "selected"; assetSearch = ""; }
                PageHost.Content = BuildAssets();
            }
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
