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
        var batch = BusyButton("识别批量链接", "正在识别…", async () =>
        {
            if (crawling)
                return;
            var links = (batchText.Text ?? "").Split(['\r', '\n'], StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries).Distinct().ToArray();
            if (links.Length is 0 or > 128 || links.Any(s => !Uri.TryCreate(s, UriKind.Absolute, out var u) || u.IsFile))
                throw new IOException("请填写 1 到 128 个完整链接，每行一个。");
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
                                throw new IOException("本次已达到 4096 项素材上限");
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
                        ["title"] = "批量素材",
                        ["assets"] = assets,
                        ["note"] = warnings.Count > 0 ? $"{warnings.Count} 项未能完整识别。{warnings[0]}" : null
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
                throw new IOException("请输入完整的 HTTP 或 HTTPS 站点地址");
            var folder = op == "mirror" ? await PickFolder() : null;
            if (op == "mirror" && folder == null)
                return;
            var generation = ++lookup;
            crawling = true;
            status.Text = "正在查找站点资源…";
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
                    Alert($"镜像已保存 · {r?["saved"]} 个文件 · {r?["failed"]} 项失败\n{r?["index"]}", r?["failed"]?.GetValue<int>() > 0);
                else
                    SetDiscovery(r, uri.AbsoluteUri);
            }
            finally { crawling = false; status.Text = ""; }
        }
        var batchCard = Card(Stack(12, Text("从链接列表识别素材", 20, Ink, true), batchText, batch));
        var siteCard = Card(Stack(12, Text("从站点查找资源", 20, Ink, true), siteUrl,
            Columns("*,Auto", new Expander
            {
                Classes = { "disclosure" },
                Header = "采集范围与其他方式",
                HorizontalContentAlignment = HorizontalAlignment.Stretch,
                Content = Stack(8, Actions(Text("最多页面"), pageCount, Text("链接深度"), depthCount), Actions(
                    BusyButton("保存离线镜像", "正在保存…", () => Collect("mirror")),
                    BusyButton("列出 WebDAV 文件", "正在读取…", () => Collect("dav"))))
            },
                BusyButton("查找资源", "正在查找…", () => Collect("crawl"), "primary")), status));
        return Stack(10, Header("网站与批量", "一次整理多个链接，或从同一站点查找素材。"),
            Sections([("批量链接", "batch", () => batchCard), ("站点采集", "link", () => siteCard)], collectSection, i => collectSection = i));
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
                saved.Text = "正在保存设置…";
                try { await save(); }
                catch (Exception e) { Alert(e.Message); }
                finally
                {
                    button.IsEnabled = true;
                    if (saved.Text == "正在保存设置…") saved.Text = "";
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
        foreach (var (key, name) in new[] { ("standard", "默认安全"), ("enhanced", "加强安全") })
            Choice(protection, "security", key, name, () => Save(new { security = key }));
        var storage = Text(folder, 13, Muted);
        var parts = Text("", 13, Muted);
        var pairing = Text(pairToken.Length > 0 ? "已配对等待浏览器连接" : "浏览器可将当前页的素材发送到桌面。", 13, Muted);
        var pair = Button(pairToken.Length == 0 ? "开始本机配对" : "复制配对码", () => Do(async () =>
        {
            if (pairToken.Length == 0)
                pairToken = (await core.Call("pair", new { local }))?.ToString() ?? "";
            if (Clipboard == null)
                throw new IOException("剪贴板暂时不可用，请重新复制配对码。");
            await Clipboard.SetTextAsync(pairToken);
            if (page == 3)
                PageHost.Content = BuildSettings();
            Alert("配对码已复制，可以粘贴到 UFD 浏览器扩展。", false);
        }));
        async Task DisconnectBrowser()
        {
            await core.Call("pair", new { stop = true });
            pairToken = "";
            if (page == 3)
                PageHost.Content = BuildSettings();
        }
        var disconnect = Button("断开", () => Do(DisconnectBrowser), "flat");
        disconnect.IsVisible = pairToken.Length > 0;
        var scanners = Stack(5);
        if (OperatingSystem.IsWindows())
        {
            scanners.Children.Add(Toggle("调用本机 Microsoft Defender 检查文件", settings?["defender_scan"]?.GetValue<bool>() == true, v => Do(() => Save(new { defender = v }))));
            scanners.Children.Add(Toggle("调用本机 ESET 检查文件", settings?["eset_scan"]?.GetValue<bool>() == true, v => Do(() => Save(new { eset = v }))));
            scanners.Children.Add(Text("勾选后，每份文件都要通过所选扫描器。加强安全还会保留无法完整检查的压缩包。云保护遵循本机设置。", 12, Muted));
        }
        scanners.Children.Add(Toggle("允许本次会话访问本地网络", local, v =>
        {
            local = v;
            if (pairToken.Length != 0)
                Do(DisconnectBrowser);
        }));
        scanners.Children.Add(Toggle("允许本次会话向 BitTorrent 节点传输分片", peers, v => peers = v));
        var scannerSection = new Expander
        {
            Classes = { "disclosure" },
            Header = "扫描器与会话权限",
            HorizontalContentAlignment = HorizontalAlignment.Stretch,
            Content = scanners
        };
        scannerSection.Expanded += (_, _) => Reveal(scanners, 2);
        var protectionCard = Card(Stack(9, Text("性能与安全", 19, Ink, true), Columns("90,*", Text("传输模式", 14, Muted), modes),
            Columns("90,*", Text("文件检查", 14, Muted), protection), scannerSection));
        var appearance = Stack(12,
            Card(Stack(6, Text("界面动效", 19, Ink, true),
                Toggle("减少动态效果", settings?["reduced_motion"]?.GetValue<bool>() == true, v => Do(() => Save(new { reduced_motion = v }))),
                Text(OperatingSystem.IsWindows() ? "Windows 关闭动画时，UFD 也会自动减少动效。" : "开启后，切换页面和操作反馈会直接显示。", 13, Muted))),
            Card(Stack(8, Text("保存位置", 19, Ink, true), storage, Actions(Button("选择目录", () => Do(async () => { if (await PickFolder() is { } f) await Save(new { folder = f }); })),
                Button("打开 UFD Files", () => Do(() => OpenFolder(root))), BusyButton("清理缓存", "清理中…", async () => Alert("已清理 " + Bytes((await core.Call("cache", new { clear = true }))!.GetValue<double>()), false))))));
        var integrations = Stack(12,
            Card(Stack(8, Text("浏览器连接", 19, Ink, true), pairing, Actions(pair, disconnect, Button("打开浏览器扩展目录", () => Do(() => OpenFolder(Path.Combine(AppContext.BaseDirectory, "browser-extension"))), "flat")))),
            Card(Stack(8, Text("媒体支持", 19, Ink, true), Text("网页素材识别与兼容 MP4 分轨合并已内置。", 13, Muted), MediaInstallPanel(), AutoSupportToggle(), MediaInstallPanel("processing"),
                Actions(Button("检查本机组件", () => Do(async () =>
                {
                    var result = await core.Call("components");
                    parts.Text = string.Join("\n", (result?.AsArray() ?? []).Select(c => Str(c, "name") + "    " + (c?["path"] == null ? "待安装" : "已找到")));
                })),
                    Button("组件来源", () => OpenWeb("https://github.com/yt-dlp/yt-dlp/releases"), "flat")), parts)));
        var power = OperatingSystem.IsWindows() ? Card(Stack(8, Text("临时电源策略", 19, Ink, true), Text("Windows 会为此操作请求管理员授权。", 13, Muted),
                Actions(Button("启用 2 分钟", () => Do(() => core.Call("power"))), Button("恢复原计划", () => Do(() => core.Call("power", new { restore = true })))))) : new Border();
        var protectionGroup = Stack(12, protectionCard, power);
        var sections = new List<(string Name, string Icon, Func<Control> Content)>
        {
            ("传输与安全", "settings", () => protectionGroup), ("外观与存储", "folder", () => appearance),
            ("组件与连接", "link", () => integrations)
        };
        if (RtxPlatform)
            sections.Add(("高级设置", "pulse", NvidiaDefaults));
        var view = Stack(10, Header("设置", "调整当前设备的传输偏好、界面和组件。"),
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
            saved.Text = "设置已保存";
            Reveal(saved, 0);
        }
        ReflectSettings();
        view.AttachedToVisualTree += (_, _) => SettingsSaved += OnSaved;
        view.DetachedFromVisualTree += (_, _) => SettingsSaved -= OnSaved;
        return view;
    }
}
