using System.Text.Json.Nodes;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Layout;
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
        var strip = Actions();
        var panel = new ContentControl { HorizontalContentAlignment = HorizontalAlignment.Stretch };
        var buttons = new List<Button>();
        int displayed = -1;
        void Select(int index)
        {
            if (displayed == index)
                return;
            displayed = index;
            remember(index);
            for (int j = 0; j < buttons.Count; j++)
            {
                SelectChoice(buttons[j], j == index);
            }
            panel.Content = null;
            panel.Content = sections[index].Content();
            Reveal(panel, 3);
        }
        foreach (var (index, item) in sections.Index())
        {
            var b = Button(item.Name, () => Select(index), "choice");
            b.Margin = new Thickness(0, 2, 4, 2);
            b.Content = Row(8, Icon(item.Icon, Teal, 15), Text(item.Name, 14, Ink));
            buttons.Add(b);
            strip.Children.Add(b);
        }
        Select(current);
        return Stack(12, strip, panel);
    }
    private Button BusyButton(string label, string pending, Func<Task> operation, string? style = null)
    {
        var b = Button(label, () => { }, style);
        b.Click += async (_, _) =>
        {
            if (!b.IsEnabled)
                return;
            b.IsEnabled = false;
            b.Content = Waiting(pending, style == "primary");
            try
            {
                await operation();
            }
            catch (Exception e) { Alert(e.Message); }
            finally { b.Content = label; b.IsEnabled = true; }
        };
        return b;
    }
    private Control BuildCollect()
    {
        var batch = BusyButton(T("识别批量链接"), T("正在识别…"), async () =>
        {
            if (crawling)
                return;
            var links = (batchText.Text ?? "").Split(['\r', '\n'], StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries).Distinct().ToArray();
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
        pageCount.ValueChanged += (_, _) => pages = (int)(pageCount.Value ?? 24);
        depthCount.ValueChanged += (_, _) => depth = (int)(depthCount.Value ?? 2);
        var status = Text("", 13, Teal);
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
            finally { crawling = false; status.Text = ""; }
        }
        var batchCard = Card(Stack(12, Text(T("从链接列表识别素材"), 20, Ink, true), batchText, batch));
        var siteCard = Card(Stack(12, Text(T("从站点查找资源"), 20, Ink, true), siteUrl,
            Columns("*,Auto", new Expander
            {
                Classes = { "disclosure" },
                Header = T("采集范围与其他方式"),
                HorizontalContentAlignment = HorizontalAlignment.Stretch,
                Content = Stack(8, Actions(Text(T("最多页面")), pageCount, Text(T("链接深度")), depthCount), Actions(
                    BusyButton(T("保存离线镜像"), T("正在保存…"), () => Collect("mirror")),
                    BusyButton(T("列出 WebDAV 文件"), T("正在读取…"), () => Collect("dav"))))
            },
                BusyButton(T("查找资源"), T("正在查找…"), () => Collect("crawl"), "primary")), status));
        return Stack(10, Header(T("网站与批量"), T("一次整理多个链接，或从同一站点查找素材。")),
            Sections([(T("批量链接"), "batch", () => batchCard), (T("站点采集"), "link", () => siteCard)], collectSection, i => collectSection = i));
    }
    private async Task Save(object changes)
    {
        await preferenceWrites.WaitAsync();
        try
        {
            var r = await core.Call("settings", changes);
            settings = r?["settings"];
            folder = ShellPath(Str(r, "folder"));
            RefreshMotion();
            ShowStatus();
            SettingsSaved?.Invoke();
        }
        catch
        {
            if (page == 3)
                PageHost.Content = BuildSettings();
            throw;
        }
        finally { preferenceWrites.Release(); }
    }
    private static CheckBox Toggle(string title, bool value, Action<bool> change)
    {
        var c = new CheckBox { Content = Text(title), IsChecked = value, Classes = { "surface" } };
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
        var choices = Actions();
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
        var view = Stack(8, Text(T("界面语言"), 19, Ink, true), choices);
        if (restartRequired)
            view.Children.Add(hint);
        return view;
    }

    private Control BuildSettings()
    {
        var saved = Text("", 13, Teal);
        saved.MinHeight = 18;
        Avalonia.Automation.AutomationProperties.SetLiveSetting(saved, Avalonia.Automation.AutomationLiveSetting.Polite);
        var modes = Actions();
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
            button.MinWidth = 92;
            button.Margin = new Thickness(0, 3, 7, 3);
            switches.Add((button, field, key));
            panel.Children.Add(button);
        }
        foreach (var (key, name) in new[] { ("lite", "Lite"), ("balanced", "Balanced"), ("ultra-fast", "UltraFast") })
            Choice(modes, "performance", key, name, () => Save(new { performance = key }));
        var protection = Actions();
        foreach (var (key, name) in new[] { ("standard", T("默认安全")), ("enhanced", T("加强安全")) })
            Choice(protection, "security", key, name, () => Save(new { security = key }));
        var storage = Text(folder, 13, Muted);
        var parts = Text("", 13, Muted);
        var pairing = Text(pairToken.Length > 0 ? T("已配对等待浏览器连接") : T("浏览器可将当前页的素材发送到桌面。"), 13, Muted);
        var pair = Button(pairToken.Length == 0 ? T("开始本机配对") : T("复制配对码"), () => Do(async () =>
        {
            if (pairToken.Length == 0)
                pairToken = (await core.Call("pair", new { local }))?.ToString() ?? "";
            if (Clipboard == null)
                throw new IOException(T("剪贴板暂时不可用，请重新复制配对码。"));
            await Clipboard.SetTextAsync(pairToken);
            if (page == 3)
                PageHost.Content = BuildSettings();
            Alert(T("配对码已复制，可以粘贴到 UFD 浏览器扩展。"), false);
        }));
        async Task DisconnectBrowser()
        {
            await core.Call("pair", new { stop = true });
            pairToken = "";
            if (page == 3)
                PageHost.Content = BuildSettings();
        }
        var disconnect = Button(T("断开"), () => Do(DisconnectBrowser), "flat");
        disconnect.IsVisible = pairToken.Length > 0;
        var scanners = Stack(5);
        if (OperatingSystem.IsWindows())
        {
            scanners.Children.Add(Toggle(T("调用本机 Microsoft Defender 检查文件"), settings?["defender_scan"]?.GetValue<bool>() == true, v => Do(() => Save(new { defender = v }))));
            scanners.Children.Add(Toggle(T("调用本机 ESET 检查文件"), settings?["eset_scan"]?.GetValue<bool>() == true, v => Do(() => Save(new { eset = v }))));
            scanners.Children.Add(Text(T("勾选后，每份文件都要通过所选扫描器。加强安全还会保留无法完整检查的压缩包。云保护遵循本机设置。"), 12, Muted));
        }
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
        var protectionCard = Card(Stack(9, Text(T("性能与安全"), 19, Ink, true), Columns("90,*", Text(T("传输模式"), 14, Muted), modes),
            Columns("90,*", Text(T("文件检查"), 14, Muted), protection), scannerSection));
        var appearance = Stack(12,
            Card(LanguageChooser(NormalizeLanguage(Str(settings, "interface_language")),
                code => Save(new { interface_language = code }), restartRequired: true)),
            Card(Stack(6, Text(T("界面动效"), 19, Ink, true),
                Toggle(T("减少动态效果"), settings?["reduced_motion"]?.GetValue<bool>() == true, v => Do(() => Save(new { reduced_motion = v }))),
                Text(OperatingSystem.IsWindows() ? T("Windows 关闭动画时，UFD 也会自动减少动效。") : T("开启后，切换页面和操作反馈会直接显示。"), 13, Muted))),
            Card(Stack(8, Text(T("保存位置"), 19, Ink, true), storage, Actions(Button(T("选择目录"), () => Do(async () => { if (await PickFolder() is { } f) await Save(new { folder = f }); })),
                Button(T("打开 UFD Files"), () => Do(() => OpenFolder(root))), BusyButton(T("清理缓存"), T("清理中…"), async () => Alert(T("已清理 ") + Bytes((await core.Call("cache", new { clear = true }))!.GetValue<double>()), false))))));
        var integrations = Stack(12,
            Card(Stack(8, Text(T("浏览器连接"), 19, Ink, true), pairing, Actions(pair, disconnect, Button(T("打开浏览器扩展目录"), () => Do(() => OpenFolder(Path.Combine(AppContext.BaseDirectory, "browser-extension"))), "flat")))),
            Card(Stack(8, Text(T("媒体支持"), 19, Ink, true), Text(T("网页素材识别与兼容 MP4 分轨合并已内置。"), 13, Muted), MediaInstallPanel(), AutoSupportToggle(), MediaInstallPanel("processing"),
                Actions(Button(T("检查本机组件"), () => Do(async () =>
                {
                    var result = await core.Call("components");
                    parts.Text = string.Join("\n", (result?.AsArray() ?? []).Select(c => Str(c, "name") + "    " + (c?["path"] == null ? T("待安装") : T("已找到"))));
                })),
                    Button(T("组件来源"), () => OpenWeb("https://github.com/yt-dlp/yt-dlp/releases"), "flat")), parts)));
        var power = OperatingSystem.IsWindows() ? Card(Stack(8, Text(T("临时电源策略"), 19, Ink, true), Text(T("Windows 会为此操作请求管理员授权。"), 13, Muted),
                Actions(Button(T("启用 2 分钟"), () => Do(() => core.Call("power"))), Button(T("恢复原计划"), () => Do(() => core.Call("power", new { restore = true })))))) : new Border();
        var protectionGroup = Stack(12, protectionCard, power);
        var sections = new List<(string Name, string Icon, Func<Control> Content)>
        {
            (T("传输与安全"), "settings", () => protectionGroup), (T("外观与存储"), "folder", () => appearance),
            (T("组件与连接"), "link", () => integrations)
        };
        if (RtxPlatform)
            sections.Add((T("高级设置"), "pulse", NvidiaDefaults));
        var view = Stack(10, Header(T("设置"), T("调整当前设备的传输偏好、界面和组件。")),
            saved, Sections(sections.ToArray(), settingsSection, i => settingsSection = i));
        void ReflectSettings()
        {
            foreach (var (button, field, value) in switches)
            {
                bool selected = Str(settings, field) == value;
                SelectChoice(button, selected);
            }
            storage.Text = folder;
        }
        void OnSaved()
        {
            ReflectSettings();
            saved.Text = T("设置已保存");
            Reveal(saved, 0);
        }
        ReflectSettings();
        view.AttachedToVisualTree += (_, _) => SettingsSaved += OnSaved;
        view.DetachedFromVisualTree += (_, _) => SettingsSaved -= OnSaved;
        return view;
    }
}
