using System.Text.Json.Nodes;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Layout;
using Avalonia.Input;
using Avalonia.Input.Platform;
using Avalonia.Media;
using static Ufd.Desktop.Design;

namespace Ufd.Desktop;

public partial class MainWindow
{
    private readonly SemaphoreSlim preferenceWrites = new(1);
    private event Action? SettingsSaved;
    private int settingsSection, collectSection;
    private Control Sections((string Name, string Icon, Func<Control> Content)[] sections, int current, Action<int> remember)
    {
        var strip = new Grid { ColumnSpacing = 4, RowSpacing = 4 };
        var panel = new ContentControl { HorizontalContentAlignment = HorizontalAlignment.Stretch };
        var buttons = new List<Button>();
        var symbols = new List<Control>();
        int displayed = -1;
        void Select(int index)
        {
            if (displayed == index)
                return;
            int direction = Math.Sign(index - displayed);
            displayed = index;
            remember(index);
            for (int j = 0; j < buttons.Count; j++)
            {
                SelectChoice(buttons[j], j == index);
                var label = (TextBlock)((StackPanel)buttons[j].Content!).Children[1];
                label.FontWeight = j == index ? FontWeight.SemiBold : FontWeight.Normal;
                label.Foreground = j == index ? Teal : Ink;
            }
            panel.Content = null;
            panel.Content = sections[index].Content();
            Reveal(panel, 8 * direction, horizontal: strip.ColumnDefinitions.Count > 1);
        }
        foreach (var (index, item) in sections.Index())
        {
            var b = Button(item.Name, () => Select(index), "choice");
            b.HorizontalAlignment = HorizontalAlignment.Stretch;
            b.MinHeight = 44;
            b.Classes.Add("sectionTab");
            b.KeyDown += (_, e) =>
            {
                if (e.KeyModifiers != KeyModifiers.None) return;
                int stride = Math.Max(1, strip.ColumnDefinitions.Count);
                int target = e.Key switch
                {
                    Key.Home => 0, Key.End => buttons.Count - 1,
                    Key.Up => index - stride, Key.Down => index + stride,
                    Key.Left => index - 1, Key.Right => index + 1,
                    _ => index
                };
                if (target == index || (uint)target >= buttons.Count) return;
                Select(target);
                buttons[target].Focus(NavigationMethod.Tab);
                e.Handled = true;
            };
            var symbol = Icon(item.Icon, Teal, 18);
            symbols.Add(symbol);
            b.Content = Row(9, symbol, Text(item.Name, 14, Ink));
            buttons.Add(b);
            strip.Children.Add(b);
        }
        Select(current);
        var rail = new Border
        {
            Child = strip, Classes = { "inset" }, Padding = new Thickness(6),
            HorizontalAlignment = HorizontalAlignment.Left, VerticalAlignment = VerticalAlignment.Top
        };
        var layout = Columns("Auto,*", rail, panel);
        layout.ColumnSpacing = 18;
        layout.RowDefinitions = new RowDefinitions("Auto,Auto");
        layout.SizeChanged += (_, e) =>
        {
            bool wide = e.NewSize.Width >= 900;
            double room = e.NewSize.Width - rail.Padding.Left - rail.Padding.Right;
            bool twoRows = buttons.Count > 2 && room < buttons.Count * (Language == DefaultLanguage ? 126 : 210);
            int columns = wide ? 1 : twoRows ? 2 : buttons.Count;
            double itemWidth = (room - strip.ColumnSpacing * (columns - 1)) / columns;
            bool textOnly = !wide && sections.Length > 2 && Language != DefaultLanguage && itemWidth < 240;
            foreach (var (i, button) in buttons.Index())
            {
                symbols[i].IsVisible = !textOnly;
                button.Padding = textOnly ? new Thickness(7, 6) : new Thickness(12, 6);
            }
            if (strip.ColumnDefinitions.Count == columns)
                return;
            // Distribute rounding in the grid. A wrapping strip can mistakenly
            // send its last button to another line at fractional display scales.
            int rows = (buttons.Count + columns - 1) / columns;
            strip.ColumnDefinitions = new ColumnDefinitions(string.Join(',', Enumerable.Repeat("*", columns)));
            strip.RowDefinitions = new RowDefinitions(string.Join(',', Enumerable.Repeat("Auto", rows)));
            rail.HorizontalAlignment = wide ? HorizontalAlignment.Left : HorizontalAlignment.Stretch;
            foreach (var (i, button) in buttons.Index())
            {
                Grid.SetRow(button, i / columns);
                Grid.SetColumn(button, i % columns);
                Grid.SetColumnSpan(button, i == buttons.Count - 1 ? columns - i % columns : 1);
                button.MinWidth = wide ? 156 : 0;
                button.HorizontalContentAlignment = wide ? HorizontalAlignment.Left : HorizontalAlignment.Center;
            }
            layout.ColumnDefinitions = new ColumnDefinitions(wide ? "Auto,*" : "*");
            layout.RowSpacing = wide ? 0 : 10;
            Grid.SetColumn(panel, wide ? 1 : 0);
            Grid.SetRow(panel, wide ? 0 : 1);
        };
        return layout;
    }
    private Button BusyButton(string label, string pending, Func<Task> operation, string? style = null)
    {
        var b = Button(label, () => { }, style);
        b.Click += async (_, _) =>
        {
            if (!b.IsEnabled)
                return;
            var normal = b.Content;
            b.IsEnabled = false;
            b.Content = Waiting(pending, style == "primary");
            try
            {
                await operation();
            }
            catch (Exception e) { Alert(e.Message); }
            finally { b.Content = normal; b.IsEnabled = true; }
        };
        return b;
    }
    private Control BuildCollect()
    {
        string[] BatchLinks() => (batchText.Text ?? "").Split(['\r', '\n'],
            StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries).Distinct().ToArray();
        var tally = Text("", 13, Muted);
        void CountLinks()
        {
            int count = BatchLinks().Length;
            tally.Text = T("{0} / 128 个链接", count);
            tally.Foreground = count > 128 ? Palette.Brush("#995028") : Muted;
        }
        CountLinks();
        batchText.TextChanged += (_, _) => CountLinks();
        Avalonia.Automation.AutomationProperties.SetName(batchText, T("每行粘贴一个链接"));
        Avalonia.Automation.AutomationProperties.SetName(siteUrl, T("站点入口链接"));
        var batch = BusyButton(T("识别批量链接"), T("正在识别…"), async () =>
        {
            if (crawling)
                return;
            var links = BatchLinks();
            if (links.Length is 0 or > 128 || links.Any(s => !Uri.TryCreate(s, UriKind.Absolute, out var u) || u.IsFile))
                throw new IOException(T("请填写 1 到 128 个完整链接，每行一个。"));
            var generation = ++lookup;
            crawling = true;
            var assets = new JsonArray();
            var warnings = new List<string>();
            var seen = new HashSet<string>();
            try
            {
                foreach (var url in links)
                {
                    if (generation != lookup)
                        return;
                    try
                    {
                        var r = await core.Call("inspect", new
                        {
                            url,
                            local
                        });
                        foreach (var a in r?["page"]?["assets"]?.AsArray() ?? [])
                        {
                            if (assets.Count >= 4096)
                                throw new IOException(T("本次已达到 4096 项素材上限"));
                            if (a != null && seen.Add(Str(a, "url")))
                                assets.Add(a.DeepClone());
                        }
                    }
                    catch (Exception e) { warnings.Add(e.Message); }
                    if (assets.Count >= 4096)
                        break;
                }
                if (generation == lookup)
                    SetDiscovery(new JsonObject
                    {
                        ["title"] = T("批量素材"),
                        ["assets"] = assets,
                        ["note"] = warnings.Count > 0 ? T("{0} 项未能完整识别。{1}", warnings.Count, warnings[0]) : null
                    }, null);
            }
            finally { crawling = false; }
        }, "primary");
        var pageCount = new NumericUpDown { Minimum = 1, Maximum = 2048, Value = pages, Width = 110 };
        var depthCount = new NumericUpDown { Minimum = 0, Maximum = 10, Value = depth, Width = 110 };
        Avalonia.Automation.AutomationProperties.SetName(pageCount, T("最多页面"));
        Avalonia.Automation.AutomationProperties.SetName(depthCount, T("链接深度"));
        pageCount.ValueChanged += (_, _) => pages = (int)(pageCount.Value ?? 24);
        depthCount.ValueChanged += (_, _) => depth = (int)(depthCount.Value ?? 2);
        var status = Text("", 13, Teal);
        status.IsVisible = false;
        async Task Collect(string op)
        {
            if (crawling)
                return;
            if (!Uri.TryCreate(siteUrl.Text?.Trim(), UriKind.Absolute, out var uri) || uri.Scheme is not ("http" or "https"))
                throw new IOException(T("请输入完整的 HTTP 或 HTTPS 站点地址"));
            var folder = op == "mirror" ? await PickFolder() : null;
            if (op == "mirror" && folder == null)
                return;
            var generation = ++lookup;
            crawling = true;
            status.Text = T("正在查找站点资源…");
            status.IsVisible = true;
            try
            {
                var r = await core.Call(op, new
                {
                    url = uri.AbsoluteUri,
                    local,
                    depth,
                    pages,
                    folder
                });
                if (generation != lookup)
                    return;
                if (op == "mirror")
                    Alert(T("镜像已保存 · {0} 个文件 · {1} 项失败\n{2}", r?["saved"], r?["failed"], r?["index"]), r?["failed"]?.GetValue<int>() > 0);
                else
                {
                    if (op == "crawl" && r is JsonObject crawled)
                    {
                        crawled["title"] = T("站点资源");
                        crawled["note"] = T("已查找 {0} 页", crawled["pages_searched"]?.GetValue<int>() ?? 0);
                    }
                    SetDiscovery(r, uri.AbsoluteUri);
                }
            }
            finally { crawling = false; status.IsVisible = false; }
        }
        var batchTitle = SectionTitle(T("从链接列表识别素材"), "link");
        var batchCard = Card(Stack(16, batchTitle, batchText,
            Columns("*,Auto", tally, batch)));
        var search = BusyButton(T("查找资源"), T("正在查找…"), () => Collect("crawl"), "primary");
        var bounds = new Expander
        {
            Classes = { "disclosure" },
            Header = T("采集范围与其他方式"),
            HorizontalContentAlignment = HorizontalAlignment.Stretch,
            Content = Stack(14,
                Actions(Row(10, Text(T("最多页面")), pageCount), Row(10, Text(T("链接深度")), depthCount)),
                Divider(), Actions(BusyButton(T("保存离线镜像"), T("正在保存…"), () => Collect("mirror"), "surface"),
                    BusyButton(T("列出 WebDAV 文件"), T("正在读取…"), () => Collect("dav"), "surface")))
        };
        var siteCard = Card(Stack(16, SectionTitle(T("从站点查找资源"), "globe"),
            AdaptivePair(siteUrl, search, Language == DefaultLanguage ? 380 : 515), bounds, status));
        var intro = Header(T("网站与批量"), T("一次整理多个链接，或从同一站点查找素材。"));
        var view = Stack(16, intro,
            Sections([(T("批量链接"), "batch", () => batchCard), (T("站点采集"), "globe", () => siteCard)], collectSection, i => collectSection = i));
        FitHeight(view, compact => intro.IsVisible = batchTitle.IsVisible = !compact);
        return view;
    }
    private async Task Save(object changes)
    {
        await preferenceWrites.WaitAsync();
        try
        {
            var r = await core.Call("settings", changes);
            settings = r?["settings"];
            ApplyTheme();
            scannerSupport = r?["scannerSupport"];
            folder = ShellPath(Str(r, "folder"));
            RefreshMotion();
            ShowStatus();
            SettingsSaved?.Invoke();
        }
        catch
        {
            if (page == 4)
                PageHost.Content = BuildSettings();
            throw;
        }
        finally { preferenceWrites.Release(); }
    }
    private static CheckBox Toggle(string title, bool value, Action<bool> change)
    {
        var c = new CheckBox { Content = Text(title), IsChecked = value, Classes = { "setting" } };
        Avalonia.Automation.AutomationProperties.SetName(c, title);
        c.IsCheckedChanged += (_, _) => change(c.IsChecked == true);
        return c;
    }
    private Control AutoSupportToggle()
    {
        var toggle = Toggle(AutoSupportLabel, settings?["auto_site_support"]?.GetValue<bool>() == true,
            v => Do(() => Save(new { auto_site_support = v })));
        toggle.IsVisible = Capability("installable") && !Capability("portable_resolver");
        return toggle;
    }
    private Control LanguageChooser(string selected, Func<string, Task> change, bool restartRequired = false)
    {
        var choices = new WrapPanel { ItemSpacing = 1, LineSpacing = 2 };
        var buttons = new List<(string Code, Button Button)>();
        var hint = Text("", 13, Muted);
        Avalonia.Automation.AutomationProperties.SetLiveSetting(hint, Avalonia.Automation.AutomationLiveSetting.Polite);
        void Reflect()
        {
            foreach (var (code, button) in buttons)
                SelectChoice(button, code == selected);
            hint.Text = selected != Language
                ? T("语言已保存，下次启动 UFD 时生效。")
                : T("语言设置会保存在此便携目录。");
        }
        foreach (var (code, name) in Languages)
        {
            var button = Button(name, () => Do(async () =>
            {
                if (code == selected || !choices.IsEnabled)
                    return;
                choices.IsEnabled = false;
                try
                {
                    await change(code);
                    selected = code;
                    Reflect();
                }
                finally { choices.IsEnabled = true; }
            }), "choice");
            button.MinWidth = 94;
            buttons.Add((code, button));
            choices.Children.Add(button);
        }
        Reflect();
        if (!restartRequired)
            return SegmentStrip(choices);
        var view = Stack(6, SectionTitle(T("界面语言"), "language"), hint);
        view.VerticalAlignment = VerticalAlignment.Center;
        return Preference(view, SegmentStrip(choices), Language == DefaultLanguage ? 530 : 615);
    }

    private Control BuildSettings()
    {
        var saved = Text("", 13, Teal);
        saved.TextWrapping = TextWrapping.NoWrap;
        saved.TextTrimming = TextTrimming.CharacterEllipsis;
        Avalonia.Automation.AutomationProperties.SetLiveSetting(saved, Avalonia.Automation.AutomationLiveSetting.Polite);
        var modes = new WrapPanel { ItemSpacing = 1, LineSpacing = 2 };
        var switches = new List<(Button Button, string Field, string Value)>();
        void Choice(WrapPanel panel, string field, string key, string name, Func<Task> save)
        {
            var button = Button(name, () => { }, "choice");
            button.Click += async (_, _) =>
            {
                if (Str(settings, field) == key)
                    return;
                button.IsEnabled = false;
                saved.Text = T("正在保存设置…");
                try { await save(); }
                catch (Exception e) { Alert(e.Message); }
                finally
                {
                    button.IsEnabled = true;
                    if (saved.Text == T("正在保存设置…")) saved.Text = "";
                }
            };
            button.MinWidth = field == "performance" ? 94 : 142;
            switches.Add((button, field, key));
            panel.Children.Add(button);
        }
        foreach (var (key, name) in new[] { ("lite", "Lite"), ("balanced", "Balanced"), ("ultra-fast", "UltraFast") })
            Choice(modes, "performance", key, name, () => Save(new { performance = key }));
        var protection = new WrapPanel { ItemSpacing = 1, LineSpacing = 2 };
        foreach (var (key, name) in new[] { ("standard", T("默认安全")), ("enhanced", T("加强安全")) })
            Choice(protection, "security", key, name, () => Save(new { security = key }));
        var storage = Text(folder, 13, Muted);
        var parts = Text("", 13, Muted);
        parts.IsVisible = false;
        var pairing = Text(pairToken.Length > 0 ? T("已配对等待浏览器连接") : T("浏览器可将当前页的素材发送到桌面。"), 13, Muted);
        var pair = Button(pairToken.Length == 0 ? T("开始本机配对") : T("复制配对码"), () => Do(async () =>
        {
            if (pairToken.Length == 0)
                pairToken = (await core.Call("pair", new { local }))?.ToString() ?? "";
            if (Clipboard == null)
                throw new IOException(T("剪贴板暂时不可用，请重新复制配对码。"));
            await Clipboard.SetTextAsync(pairToken);
            if (page == 4)
                PageHost.Content = BuildSettings();
            Alert(T("配对码已复制，可以粘贴到 UFD 浏览器扩展。"), false);
        }));
        async Task DisconnectBrowser()
        {
            await core.Call("pair", new { stop = true });
            pairToken = "";
            if (page == 4)
                PageHost.Content = BuildSettings();
        }
        var disconnect = Button(T("断开"), () => Do(DisconnectBrowser), "flat");
        disconnect.IsVisible = pairToken.Length > 0;
        var scanners = Stack(5);
        scanners.Children.Add(Text("HyperShield-EXLite v2.0 Reinforced", 14, Teal, true));
        scanners.Children.Add(Text(T("按需检查文件类型、伪装后缀和 ZIP 结构，限量抽查包内文档与媒体。未启用扫描器时，加强安全会保留文件。"), 12, Muted));
        // A portable settings file can carry Windows choices to another OS.
        bool useDefender = settings?["defender_scan"]?.GetValue<bool>() == true;
        bool useEset = settings?["eset_scan"]?.GetValue<bool>() == true;
        if (OperatingSystem.IsWindows() || useDefender)
            scanners.Children.Add(Toggle(T("调用本机 Microsoft Defender 检查文件"), useDefender, v => Do(() => Save(new { defender = v }))));
        if (OperatingSystem.IsWindows() || useEset)
            scanners.Children.Add(Toggle(T("调用本机 ESET 检查文件"), useEset, v => Do(() => Save(new { eset = v }))));
        if (OperatingSystem.IsWindows() || useDefender || useEset)
            scanners.Children.Add(Text(T("勾选后，每份文件都要通过所选扫描器。加强安全还会保留无法完整检查的压缩包。云保护遵循本机设置。"), 12, Muted));
        scanners.Children.Add(Toggle(T("允许本次会话访问本地网络"), local, v =>
        {
            local = v;
            if (pairToken.Length != 0)
                Do(DisconnectBrowser);
        }));
        scanners.Children.Add(Toggle(T("允许本次会话向 BitTorrent 节点传输分片"), peers, v => peers = v));
        var scannerSection = new Expander
        {
            Classes = { "disclosure" },
            Header = T("扫描器与会话权限"),
            HorizontalContentAlignment = HorizontalAlignment.Stretch,
            Content = scanners
        };
        scannerSection.Expanded += (_, _) => Reveal(scanners, 2);
        var scanNotice = Text("", 13, Palette.Brush("#825824"));
        Avalonia.Automation.AutomationProperties.SetLiveSetting(scanNotice, Avalonia.Automation.AutomationLiveSetting.Polite);
        var protectionCard = Card(Stack(14, SectionTitle(T("性能与安全"), "shield"), Divider(),
            Preference(Text(T("传输模式"), 15), SegmentStrip(modes)),
            Toggle(T("跨会话复用线路数据"), settings?["route_history"]?.GetValue<bool>() == true,
                v => Do(() => Save(new { route_history = v }))),
            Text(T("仅记录公开 HTTPS 来源的哈希和性能数据。30 分钟内有效，关闭即清空已保存的数据。"), 12, Muted),
            Preference(Text(T("文件检查"), 15), SegmentStrip(protection)), scanNotice, scannerSection));
        var protectionGroup = Stack(14, protectionCard);
        if (OperatingSystem.IsWindows())
        {
            var power = Stack(7, SectionTitle(T("临时电源策略"), "power"),
                Text(T("Windows 会为此操作请求管理员授权。"), 13, Muted));
            var powerActions = Actions(Button(T("启用 2 分钟"), () => Do(() => core.Call("power")), "task"),
                Button(T("恢复原计划"), () => Do(() => core.Call("power", new { restore = true })), "flat"));
            protectionGroup.Children.Add(Card(Preference(power, powerActions, Language == DefaultLanguage ? 555 : 740)));
        }
        var language = LanguageChooser(SelectedLocale(), SelectLocale, restartRequired: true);
        var motion = Toggle(T("减少动态效果"), settings?["reduced_motion"]?.GetValue<bool>() == true,
            v => Do(() => Save(new { reduced_motion = v })));
        var motionHint = Text(OperatingSystem.IsWindows() ? T("Windows 关闭动画时，UFD 也会自动减少动效。")
            : T("开启后，切换页面和操作反馈会直接显示。"), 13, Muted);
        motion.Content = Stack(3, Text(T("减少动态效果"), 15), motionHint);
        motion.Margin = new Thickness(-10, 0);
        var changeFolder = Button(T("选择目录"), () => Do(async () =>
        {
            if (await PickFolder() is { } f)
                await Save(new { folder = f });
        }), "task");
        var folderActions = Actions(
            Button(T("打开 UFD Files"), () => Do(() => OpenFolder(root)), "surface"),
            BusyButton(T("清理缓存"), T("清理中…"), async () =>
                Alert(T("已清理 ") + Bytes((await core.Call("cache", new { clear = true }))!.GetValue<double>()), false), "flat"));
        var dark = Toggle(T("墨青深色模式"), settings?["dark_theme"]?.GetValue<bool>() == true,
            value => Do(() => Save(new { dark_theme = value })));
        dark.Margin = new Thickness(-10, 0);
        var appearance = Stack(14, Card(Stack(15, language, Divider(), dark, Divider(), motion)),
            Card(Stack(14, Preference(Stack(7, SectionTitle(T("保存位置"), "folder"), storage), changeFolder, 390),
                Divider(), folderActions)));

        var connection = Card(Stack(10, SectionTitle(T("浏览器连接"), "globe"), pairing,
            Actions(pair, disconnect, Button(T("打开浏览器扩展目录"), () =>
                Do(() => OpenFolder(Path.Combine(AppContext.BaseDirectory, "browser-extension"))), "flat"))));
        var checkParts = BusyButton(T("检查本机组件"), T("正在检查…"), async () =>
        {
            var result = await core.Call("components");
            parts.Text = string.Join("\n", (result?.AsArray() ?? []).Select(c => Str(c, "name") + "    " + (c?["path"] == null ? T("待安装") : T("已找到"))));
            parts.IsVisible = !string.IsNullOrEmpty(parts.Text);
            if (parts.IsVisible)
                Reveal(parts, 4);
        }, "surface");
        var media = Card(Stack(12, SectionTitle(T("媒体支持"), "video"),
            Text(T("网页素材识别与兼容 MP4 分轨合并已内置。"), 13, Muted), Divider(), MediaInstallPanel(),
            AutoSupportToggle(), MediaInstallPanel("processing"), Divider(),
            Actions(checkParts, Button(T("组件来源"), () => OpenWeb("https://github.com/yt-dlp/yt-dlp/releases"), "flat")), parts));
        var integrations = Stack(14, connection, media);
        var sections = new List<(string Name, string Icon, Func<Control> Content)>
        {
            (T("传输与安全"), "settings", () => protectionGroup), (T("外观与存储"), "folder", () => appearance),
            (T("组件与连接"), "link", () => integrations)
        };
        if (RtxPlatform)
            sections.Add((T("高级设置"), "pulse", NvidiaDefaults));
        sections.Add((T("使用政策"), "shield", () => Card(Stack(14,
            SectionTitle(T("使用政策 v{0}", policyVersion), "shield"), PolicyReader()))));
        var caption = Text(T("调整当前设备的传输偏好、界面和组件。"), 14, Muted);
        var view = Stack(16, PageHeading(T("设置"), caption, saved),
            Sections(sections.ToArray(), settingsSection, i => settingsSection = i));
        FitHeight(view, compact =>
        {
            caption.IsVisible = !compact;
            view.Spacing = compact ? 8 : 16;
        });
        void ReflectSettings()
        {
            foreach (var (button, field, value) in switches)
            {
                bool selected = Str(settings, field) == value;
                SelectChoice(button, selected);
            }
            storage.Text = folder;
            bool defender = settings?["defender_scan"]?.GetValue<bool>() == true;
            bool eset = settings?["eset_scan"]?.GetValue<bool>() == true;
            var missing = new List<string>(2);
            if (defender && scannerSupport?["defender"]?.GetValue<bool>() == false) missing.Add("Microsoft Defender");
            if (eset && scannerSupport?["eset"]?.GetValue<bool>() == false) missing.Add("ESET");
            scanNotice.Text = missing.Count > 0
                ? T("未找到已选的 {0}。扫描完成前，文件会留在待确认。", string.Join(" / ", missing))
                : defender && scannerSupport?["defender_running"]?.GetValue<bool>() == false
                    ? T("Microsoft Defender 服务未运行。文件会保留在待确认，待服务可用后可重新检查。")
                : Str(settings, "security") != "enhanced" || defender || eset ? ""
                : OperatingSystem.IsWindows()
                    ? T("加强安全需要本机扫描器。请在下方选择，否则文件将留在待确认。")
                    : T("此平台暂未接入文件扫描器。加强安全会保留文件，无法完成交付。");
            scanNotice.IsVisible = !string.IsNullOrEmpty(scanNotice.Text);
        }
        void OnSaved()
        {
            ReflectSettings();
            saved.Text = T("设置已保存");
            Reveal(saved, 5);
        }
        ReflectSettings();
        view.AttachedToVisualTree += (_, _) => SettingsSaved += OnSaved;
        view.DetachedFromVisualTree += (_, _) => SettingsSaved -= OnSaved;
        return view;
    }
}
