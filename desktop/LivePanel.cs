using System.Text.Json;
using System.Text.Json.Nodes;
using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Layout;
using Avalonia.Media;
using static Ufd.Desktop.Design;

namespace Ufd.Desktop;

public partial class MainWindow
{
    private static string SessionName(WebLifetime lifetime) => lifetime switch
    {
        WebLifetime.Remember => T("保持登录"),
        WebLifetime.Session => T("本次会话"),
        _ => T("临时浏览")
    };

    private Control WebWorkspace(LiveWebControl web, WebProfiles profiles, Border frame, out Control ribbon)
    {
        var prefs = profiles.Preferences;
        var site = Text("", 13, Ink, true);
        site.MaxLines = 1;
        site.TextTrimming = TextTrimming.CharacterEllipsis;
        site.VerticalAlignment = VerticalAlignment.Center;
        var count = Text("", 13, Teal, true);
        var tray = Stack(6);
        var panel = new ScrollViewer { HorizontalScrollBarVisibility = Avalonia.Controls.Primitives.ScrollBarVisibility.Disabled };
        var drawer = Card(panel, 14);
        drawer.IsVisible = false;
        var area = Columns("*,Auto", frame, drawer);
        area.ColumnSpacing = 0;
        var empty = T("播放视频或滚动网页，识别到的素材会出现在这里。");
        var hint = Text(empty, 13, Muted);
        var search = new TextBox { PlaceholderText = T("搜索名称或网站") };
        AutomationProperties.SetName(search, T("搜索实时素材"));
        var matches = Text("", 12, Muted);
        var found = Stack(10, Text(T("实时素材"), 18, Ink, true), hint, search, matches, tray);
        var contents = new ContentControl { HorizontalContentAlignment = HorizontalAlignment.Stretch };
        var title = Text("", 13, Teal, true);
        var zoomOut = Button("−", () => web.Zoom(-.1), "flat");
        var zoomIn = Button("+", () => web.Zoom(.1), "flat");
        var reset = Button("100%", () => web.Zoom(0), "flat");
        var zoom = Row(0, zoomOut, reset, zoomIn);
        string currentTab = "";
        var session = Button(SessionName(prefs.Lifetime), () => Show("privacy"), "surface");
        var live = Button(T("实时素材"), () => Show("live"), "surface");
        live.Content = Row(6, Icon("assets", Teal, 16), count);
        var shield = Button("HyperShield Web", () => Show("privacy"), "flat");
        SetGlyph(shield, "shield", "HyperShield Web");
        var tools = Columns("*,Auto,Auto,Auto,Auto", site, zoom, shield, session, live);
        tools.ColumnSpacing = 5;
        ribbon = tools;
        var close = Button(T("收起侧栏"), () => Show(""), "flat");
        SetGlyph(close, "close", T("收起侧栏"));
        var header = Columns("*,Auto", title, close);
        title.VerticalAlignment = VerticalAlignment.Center;
        panel.Content = Stack(10, header, contents);
        void Resize()
        {
            bool small = area.Bounds.Width < 720;
            zoom.IsVisible = area.Bounds.Width > 780;
            site.IsVisible = area.Bounds.Width > 560;
            frame.IsVisible = !small || !drawer.IsVisible;
            drawer.Width = small ? Math.Max(1, area.Bounds.Width) : Math.Clamp(area.Bounds.Width * .31, 300, 385);
            area.ColumnSpacing = drawer.IsVisible && !small ? 10 : 0;
        }
        void Show(string tab, bool redraw = false)
        {
            currentTab = !redraw && currentTab == tab ? "" : tab;
            drawer.IsVisible = currentTab != "";
            Resize();
            if (!drawer.IsVisible)
                return;
            bool privacy = currentTab == "privacy";
            title.Text = privacy ? "HyperShield Web" : T("当前网页");
            contents.Content = privacy ? WebOptions(web, profiles, () => Show("privacy", true)) : found;
            if (!redraw)
            {
                panel.Offset = default;
                Reveal(drawer, 7, horizontal: true);
            }
        }
        string lastSite = "";
        bool lastFilters = false;
        web.Changed += _ =>
        {
            string host = web.Current?.GetLeftPart(UriPartial.Authority) ?? "";
            site.Text = host;
            ToolTip.SetTip(site, host);
            ToolTip.SetTip(shield, "HyperShield Web · " + T("已过滤 {0} 次请求", web.Blocked));
            if (currentTab == "privacy" && (lastSite != host || lastFilters != web.HasFilters))
                Show("privacy", true);
            lastSite = host;
            lastFilters = web.HasFilters;
        };
        area.SizeChanged += (_, _) => Resize();

        // Preserve checkbox instances (and keyboard focus) while the page adds assets.
        var rows = new Dictionary<string, CheckBox>(StringComparer.Ordinal);
        void Filter()
        {
            string query = search.Text?.Trim() ?? "";
            int visible = 0;
            foreach (var (url, row) in rows)
            {
                row.IsVisible = query.Length == 0 ||
                    AutomationProperties.GetName(row)?.Contains(query, StringComparison.CurrentCultureIgnoreCase) == true ||
                    WebAddress(url)?.IdnHost.Contains(query, StringComparison.OrdinalIgnoreCase) == true;
                if (row.IsVisible) visible++;
            }
            matches.IsVisible = query.Length > 0;
            matches.Text = T("匹配 {0} 项", visible);
        }
        search.TextChanged += (_, _) => Filter();
        bool running = false, again = false, reflecting = false;
        int selectionEpoch = 0;
        string previous = "";
        void Clear()
        {
            previous = "";
            tray.Children.Clear();
            rows.Clear();
            search.Text = "";
            Filter();
            count.Text = T("实时素材 · {0}", 0);
            hint.Text = empty;
        }
        Clear();
        web.PageChanged += Clear;
        web.MaterialsChanged += () =>
        {
            again = true;
            if (!running)
                Do(Refresh);
        };
        async Task Refresh()
        {
            running = true;
            try
            {
                while (again && web == liveWeb && web.PickerReady && LiveHost.IsVisible)
                {
                    again = false;
                    int revision = web.Revision;
                    int epoch = selectionEpoch;
                    JsonNode? data;
                    try { data = await web.ReadMaterialsAsync(live: true); }
                    catch (Exception) when (web != liveWeb || revision != web.Revision) { continue; }
                    if (web != liveWeb || revision != web.Revision || data?["page"] is not JsonObject rendered ||
                        rendered["assets"] is not JsonArray raw)
                        continue;
                    string signature = data.ToJsonString();
                    if (previous == signature)
                        continue;
                    // Match candidates through the same Rust normalizer used by the full material list.
                    var result = await core.Call("rendered-assets", new {page = rendered});
                    if (web != liveWeb || !LiveHost.IsVisible || revision != web.Revision || epoch != selectionEpoch ||
                        result?["page"]?["assets"] is not JsonArray assets || result["indices"] is not JsonArray indices)
                        continue;
                    var marked = (data["selected"]?.AsArray() ?? []).Select(n => n!.GetValue<int>()).ToHashSet();
                    var visible = new HashSet<string>(StringComparer.Ordinal);
                    reflecting = true;
                    for (int i = 0; i < raw.Count && i < indices.Count; i++)
                    {
                        if (indices[i] is not JsonValue map || !map.TryGetValue<int>(out int index) ||
                            (uint)index >= (uint)assets.Count || assets[index] is not { } asset)
                            continue;
                        string url = Str(asset, "url");
                        if (!visible.Add(url))
                            continue;
                        string label = Str(asset, "title");
                        if (!rows.TryGetValue(url, out var check))
                        {
                            var text = Text(label, 13, Ink);
                            text.MaxLines = 2;
                            text.TextTrimming = TextTrimming.CharacterEllipsis;
                            check = new CheckBox { Classes = { "surface", "asset" }, HorizontalAlignment = HorizontalAlignment.Stretch,
                                Content = Stack(3, text, Text(WebAddress(url)?.IdnHost ?? "", 11, Muted)) };
                            AutomationProperties.SetName(check, label);
                            check.IsCheckedChanged += (_, _) =>
                            {
                                if (reflecting || check.Tag is not string entry || revision != web.Revision)
                                    return;
                                bool selected = check.IsChecked == true;
                                selectionEpoch++;
                                previous = "";
                                Do(async () =>
                                {
                                    var accepted = await web.PickerAsync($"toggle({entry},{(selected ? "true" : "false")})");
                                    if (accepted?.GetValue<bool>() != true)
                                    {
                                        previous = "";
                                        hint.Text = T("已达到选择上限。");
                                        if (!running) { again = true; await Refresh(); }
                                    }
                                });
                            };
                            rows.Add(url, check);
                            tray.Children.Add(check);
                        }
                        else if (AutomationProperties.GetName(check) != label &&
                            check.Content is StackPanel summary && summary.Children[0] is TextBlock caption)
                        {
                            caption.Text = label;
                            AutomationProperties.SetName(check, label);
                        }
                        check.Tag = raw[i]?.ToJsonString();
                        check.IsChecked = marked.Contains(i);
                    }
                    foreach (var pair in rows.Where(p => !visible.Contains(p.Key)).ToArray())
                    {
                        tray.Children.Remove(pair.Value);
                        rows.Remove(pair.Key);
                    }
                    reflecting = false;
                    previous = signature;
                    Filter();
                    count.Text = T("实时素材 · {0}", rows.Count);
                    hint.Text = rows.Count == 0 ? empty : T("已选 {0} 项 · 在素材列表中确认下载。登录可见的内容可能无法独立下载。", marked.Count);
                }
            }
            catch (Exception)
            {
                if (web == liveWeb)
                    hint.Text = T("实时识别暂不可用，仍可手动打开素材列表。");
            }
            finally { reflecting = running = false; }
        }
        return area;
    }

    private Control WebOptions(LiveWebControl web, WebProfiles profiles, Action redraw)
    {
        var prefs = profiles.Preferences;
        var site = web.Current;
        Control Choices(string[] options, int current, Action<int> change)
        {
            var actions = Actions();
            foreach (var (i, label) in options.Index())
            {
                var item = Button(label, () =>
                {
                    if (i == current) return;
                    Do(() =>
                    {
                        change(i);
                        profiles.Save();
                        web.ApplyProtection();
                        redraw();
                        return Task.CompletedTask;
                    });
                }, "choice");
                SelectChoice(item, i == current);
                actions.Children.Add(item);
            }
            return SegmentStrip(actions);
        }
        var lifetime = Actions();
        foreach (var mode in Enum.GetValues<WebLifetime>())
        {
            var button = BusyButton(SessionName(mode), T("正在打开…"), async () =>
            {
                if (web != liveWeb || mode == prefs.Lifetime || web.Current is not { } origin)
                    return;
                var old = prefs.Lifetime;
                prefs.Lifetime = mode;
                try { profiles.Save(); }
                catch { prefs.Lifetime = old; throw; }
                // Never replay an OAuth callback, query string or signed link into another profile.
                CloseLivePage();
                await OpenLivePage(new Uri(origin.GetLeftPart(UriPartial.Authority)));
            }, "choice");
            SelectChoice(button, mode == prefs.Lifetime);
            lifetime.Children.Add(button);
        }
        var options = Stack(11, Text(site?.IdnHost ?? "", 16, Ink, true),
            Text(T("直接在网站登录。切换后打开网站首页，登录状态互相隔离。"), 13, Muted),
            SegmentStrip(lifetime), Text(prefs.Lifetime switch
            {
                WebLifetime.Session => T("关闭网页后仍保留，退出 UFD 时清理。"),
                WebLifetime.Remember => T("保存在本机 UFD Files 中，跨启动保留。"),
                _ => T("使用隐私窗口，关闭网页即结束。")
            }, 13, Muted), Divider(), Text(T("跟踪防护"), 15, Ink, true),
            Choices([T("兼容"), T("平衡"), T("严格")], prefs.Privacy, i => prefs.Privacy = i),
            Text(web.TrackingSupported ? T("已拒绝 {0} 次权限或弹窗请求", web.Denied) : T("当前运行时不支持跟踪防护设置。"), 12, Muted),
            Divider(), Text(T("网页过滤"), 15, Ink, true));
        if (web.HasFilters)
        {
            options.Children.Add(Choices([T("关闭"), T("开启")], prefs.Filtering ? 1 : 0, i => prefs.Filtering = i == 1));
            options.Children.Add(Choices([T("轻度"), T("标准"), T("严格")], prefs.Strength - 1, i => prefs.Strength = i + 1));
            if (site != null)
            {
                options.Children.Add(Text(T("仅此网站"), 13, Ink, true));
                options.Children.Add(Choices([T("跟随全局"), T("开启"), T("关闭")],
                    prefs.Override(site) switch { true => 1, false => 2, _ => 0 },
                    i => prefs.Override(site, i == 0 ? null : i == 1)));
            }
            options.Children.Add(Text(T("已过滤 {0} 次请求", web.Blocked), 13, Muted));
            if (web.Paused || web.Filtering)
                options.Children.Add(Button(web.Paused ? T("恢复过滤") : T("在此站暂停过滤"),
                    () => { web.PauseFiltering(); redraw(); }, "surface"));
        }
        else
            options.Children.Add(Button(T("选择过滤插件"), () => Navigate(3), "surface"));
        options.Children.Add(Divider());
        var confirmation = Stack(6);
        void Confirm(bool all)
        {
            confirmation.Children.Clear();
            confirmation.Children.Add(Text(all ? T("将退出当前配置中的所有网站。") : T("将清除此网站的数据并返回首页。"), 13, Muted));
            var origin = web.Current?.GetLeftPart(UriPartial.Authority);
            confirmation.Children.Add(Actions(BusyButton(T("确认清除"), T("正在处理…"), async () =>
            {
                if (web != liveWeb || origin == null || web.Current?.GetLeftPart(UriPartial.Authority) != origin)
                    return;
                await web.ClearSiteAsync(all);
                confirmation.Children.Clear();
            }, "surface"), Button(T("取消"), confirmation.Children.Clear, "flat")));
        }
        options.Children.Add(Actions(Button(T("清除此站"), () => Confirm(false), "flat"),
            Button(T("清除当前配置"), () => Confirm(true), "flat")));
        options.Children.Add(confirmation);
        return options;
    }
}
