using System.Text.Json.Nodes;
using Avalonia.Controls;
using Avalonia.Layout;
using static Ufd.Desktop.Design;

namespace Ufd.Desktop;

public partial class MainWindow
{
    private JsonNode? pluginCatalog;
    private bool pluginBusy, checkingCatalog;
    private int pluginChange, filterRequest;
    private TextBlock? pluginStatus;
    private StackPanel? pluginRows;
    private Button? pluginRefresh;
    private readonly List<Button> patchTabs = [];
    private int patchTab;
    private JsonNode? componentPlan;
    private string? localManifest;
    private bool componentBusy;
    private string SelectedLocale()
    {
        string extra = Str(settings, "patch_language");
        return IsPack(extra) ? extra : NormalizeLanguage(Str(settings, "interface_language"));
    }
    private Task SelectLocale(string code) => IsPack(code)
        ? Save(new { patch_language = code })
        : Save(new { interface_language = code });

    private void PluginProgress(JsonNode value)
    {
        if ((pluginBusy || componentBusy) && pluginStatus != null)
            pluginStatus.Text = T(componentBusy ? "正在获取组件 · {0}" : "正在通过 UltraFast 下载 · {0}", Bytes(value["done"]?.GetValue<long>() ?? 0));
    }

    private Control BuildPlugins()
    {
        pluginStatus = Text("", 13, Muted);
        pluginStatus.VerticalAlignment = VerticalAlignment.Center;
        pluginRows = Stack(12);
        pluginRefresh = Button(T("刷新目录"), () => Do(() => ManagePlugin("refresh")), "surface");
        var banner = AdaptivePair(Columns("Auto,*", Icon("plugins", Teal, 22), pluginStatus), pluginRefresh, 520);
        patchTabs.Clear();
        var categories = Actions();
        foreach (var caption in new[] { T("网页过滤"), T("网站适配"), T("语言包"), T("程序更新"), T("识别扩展") })
        {
            var index = patchTabs.Count;
            var tab = Button(caption, () => { patchTab = index; DrawPlugins(); }, "choice");
            patchTabs.Add(tab);
            categories.Children.Add(tab);
        }
        var body = Stack(16, Header(T("插件"), T("按需安装，随时停用或卸载。插件只在使用相关功能时加载。")),
            categories, Card(banner, 14), pluginRows);
        // Keep the existing default filter tab. Put discovery next to website packs.
        categories.Children.Move(4, 2);
        if (liveWeb != null)
            body.Children.Insert(1, Button(T("返回内置网页"), () => SetLiveVisible(true), "surface"));
        DrawPlugins();
        if (!pluginBusy && !checkingCatalog && patchTab != 3)
            Do(() => ManagePlugin("refresh"));
        return body;
    }

    private async Task ManagePlugin(string action, string plugin = "")
    {
        bool refresh = action == "refresh";
        if (pluginBusy || (refresh && checkingCatalog))
            return;
        if (refresh)
            checkingCatalog = true;
        else
        {
            pluginBusy = true;
            pluginChange++;
        }
        int ticket = pluginChange;
        try
        {
            DrawPlugins();
            if (pluginCatalog == null)
            {
                pluginCatalog = await core.Call("web-plugins");
                DrawPlugins();
            }
            var revision = pluginCatalog?["revision"]?.GetValue<ulong>();
            var next = await core.Call("web-plugins", new { action, plugin, revision });
            if (refresh && ticket != pluginChange)
            {
                // A local change can finish while GitHub is still responding. Never
                // replace it with an older snapshot from the pending refresh.
                if (pluginBusy)
                    return;
                ticket = pluginChange;
                next = await core.Call("web-plugins");
                if (ticket != pluginChange)
                    return;
            }
            pluginCatalog = next;
            await LoadWebFilters(liveWeb);
            if (!refresh && (action is "disable" or "remove") && plugin.StartsWith("lang-", StringComparison.Ordinal) &&
                !IsPack(Str(settings,"patch_language")) && Str(settings,"patch_language") != "")
                await SelectLocale(Str(settings, "interface_language"));
        }
        catch (IOException error) when (error.Message.Contains("plugin catalog changed", StringComparison.Ordinal))
        {
            pluginCatalog = await core.Call("web-plugins");
            Alert(T("插件目录已更新，请核对新版本后重新选择安装。"), false);
        }
        finally
        {
            if (refresh) checkingCatalog = false;
            else pluginBusy = false;
            DrawPlugins();
        }
    }

    private void DrawPlugins()
    {
        if (pluginRows == null || pluginStatus == null || pluginRefresh == null || page != 3)
            return;
        for (int i = 0; i < patchTabs.Count; i++)
        {
            SelectChoice(patchTabs[i], patchTab == i);
            patchTabs[i].IsEnabled = !componentBusy && !pluginBusy;
        }
        pluginRows.Children.Clear();
        pluginRows.IsEnabled = !pluginBusy && !componentBusy;
        pluginRefresh.IsVisible = patchTab != 3;
        if (patchTab == 3) { DrawComponents(); return; }
        pluginRefresh.IsEnabled = !pluginBusy && !checkingCatalog;
        pluginStatus.Text = pluginBusy ? T("正在处理…")
            : checkingCatalog ? T("正在校验插件目录…")
            : pluginCatalog == null ? T("插件目录暂不可用。")
            : pluginCatalog["offline"]?.GetValue<bool>() == true
                ? T("未能验证在线目录，正在使用本地已签名目录。")
                : Str(pluginCatalog,"source") == "github"
                    ? T("GitHub 官方目录 · 已验签 · 第 {0} 版", Str(pluginCatalog, "revision"))
                    : T("本地目录 · 已验签 · 第 {0} 版", Str(pluginCatalog,"revision"));
        pluginRows.Children.Add(Text(patchTab switch {
            4 => T("按需开启。仅匹配指定资源字段，部分扩展会查询对应网站的公开目录。"),
            1 => T("只读取页面中指定的资源属性。下次识别链接或刷新网页时生效。"),
            2 => T("选择语言后重启生效。缺失的译文将使用内置语言。"),
            _ => T("规则包只提供域名匹配列表，无法读取网页内容、密码或登录凭据。")
        }, 13, Muted));
        if (pluginBusy || checkingCatalog && pluginCatalog == null)
            pluginRows.Children.Add(Waiting(T("正在处理…")));
        var suggestion = WebAddress(source)?.Host switch
        {
            "github.com" or "huggingface.co" => "developer-plus",
            "archive.org" => "archive-plus",
            "arxiv.org" => "academic-plus",
            "dropbox.com" or "www.dropbox.com" => "cloud-plus",
            _ => ""
        };
        foreach (var item in (pluginCatalog?["entries"]?.AsArray() ?? [])
            .OrderByDescending(a => Str(a?["manifest"], "id") == suggestion))
        {
            var manifest = item!["manifest"];
            string id = Str(manifest, "id"), installed = Str(item, "installed");
            var section = Str(manifest,"permission") switch { "site.assets" => 1, "ui.language" => 2, "discovery.extract" => 4, _ => 0 };
            if (section != patchTab) continue;
            bool compatible = item["compatible"]!.GetValue<bool>(), enabled = item["enabled"]!.GetValue<bool>();
            bool damaged = item["damaged"]!.GetValue<bool>();
            var description = id switch
            {
                "adblock" => T("在内置网页中拦截来自已知广告服务的请求。"),
                "metrics" => T("减少第三方统计、访问分析和会话记录请求。"),
                _ => T("内置网页的可选域名过滤规则。")
            };
            if (manifest?["ui"]?["description"] is JsonArray copy && copy.Count == 3)
                description = PackDescription(copy[0]?.ToString() ?? "",
                    copy[NativeLanguage switch { "en" => 1, "fr" => 2, _ => 0 }]?.ToString() ?? description);
            string state = item["withdrawn"]?.GetValue<bool>() == true ? T("已下架，已停用")
                : damaged ? T("校验失败，已停用") : installed != ""
                ? $"v{installed}  ·  " + (enabled ? T("已启用") : T("已停用"))
                : compatible ? T("可安装") : T("当前平台或版本不兼容");
            var actions = Actions();
            void Add(string title, string op, string style = "surface") =>
                actions.Children.Add(Button(title, () => Do(() => ManagePlugin(op, id)), style));
            if (!checkingCatalog && compatible && (installed == "" || item["update"]!.GetValue<bool>()))
                Add(installed != "" ? T("更新") : T("安装"), "install", "primary");
            if (installed != "" && compatible)
                Add(enabled ? T("停用") : T("启用"), enabled ? "disable" : "enable");
            if (section == 2 && enabled && manifest?["ui"]?["examples"] is JsonArray { Count: > 0 } examples)
            {
                var code = examples[0]!.ToString();
                if (IsPack(code))
                {
                    if (code == SelectedLocale()) state = code == Language ? T("当前语言") : T("语言已保存，下次启动 UFD 时生效。");
                    else actions.Children.Insert(0, Button(T("应用语言"), () => Do(async () =>
                    {
                        await SelectLocale(code);
                        DrawPlugins();
                    }), "primary"));
                }
            }
            if (Str(item, "previous") is { Length: > 0 } previous)
                Add(T("回退到 {0}", previous), "rollback");
            if (installed != "" || damaged)
                Add(T("卸载"), "remove", "flat");
            string detail = $"v{Str(manifest, "version")}   ·   {Bytes(manifest!["size"]!.GetValue<long>())}   ·   {(section == 0 ? "Windows" : T("全部平台"))}   ·   UFD ≥ {Str(manifest, "minimum")}";
            var info = Stack(6, Text((section == 0 ? "HyperShield Web  ·  " : "") + Str(manifest, "name"), 18, Ink, true),
                Text(description, 14, Muted), Text(detail, 12, Muted));
            if (section is 1 or 4 && manifest?["ui"]?["examples"] is JsonArray attrs)
                info.Children.Add(Text(string.Join("  ·  ", attrs.Select(a => a?.ToString())), 12, Teal));
            if (section == 4)
            {
                var access = T("网页资源字段") + (id switch {
                    "developer-plus" or "archive-plus" => "  +  " + T("公开目录"),
                    "cloud-plus" or "academic-plus" => "  +  " + T("分享链接"),
                    _ => ""
                });
                info.Children.Add(Text(T("授权范围") + "  ·  " + access, 12, Muted));
                if (id == suggestion) info.Children.Insert(0, Text(T("适合当前链接"), 12, Teal, true));
            }
            var icon = IconWell(id switch {
                "media-plus" => "video", "developer-plus" => "developer", "gallery-plus" => "image",
                "academic-plus" => "file", "cloud-plus" => "cloud", "archive-plus" => "folder",
                "metrics" => "pulse", _ => section is 1 or 4 ? "plugins" : "shield"
            }, size: 46);
            if (section == 2)
            {
                string mark = id switch {
                    "lang-zh-tw" => "繁", "lang-ja" => "あ",
                    _ when id.StartsWith("lang-", StringComparison.Ordinal) && id.Length >= 7 => id.Substring(5,2).ToUpperInvariant(),
                    _ => "Aa"
                };
                var letter = Text(mark, 18, Teal, true);
                letter.HorizontalAlignment = HorizontalAlignment.Center;
                icon.Child = letter;
            }
            var head = Columns("Auto,*", icon, info);
            pluginRows.Children.Add(Card(Stack(14, head, Divider(),
                AdaptivePair(Text(state, 14, Teal, true), actions, 570 * LabelScale, 130)), 20));
        }
        if (!pluginBusy)
            RevealRows(pluginRows);
    }

    private async Task LoadWebFilters(LiveWebControl? browser)
    {
        int ticket = ++filterRequest;
        var data = await core.Call("web-plugins", new {action = "rules"});
        if (ticket != filterRequest) return;
        RegisterPacks(data?["languages"]);
        if (browser != null && liveWeb == browser)
        {
            browser.SiteRules = data?["sites"]?.ToJsonString() ?? "[]";
            browser.SetFilters(new WebFilters(data));
        }
    }
}
