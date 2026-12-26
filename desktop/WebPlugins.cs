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

    private void PluginProgress(JsonNode value)
    {
        if (pluginBusy && pluginStatus != null)
            pluginStatus.Text = T("正在通过 UltraFast 下载 · {0}", Bytes(value["done"]?.GetValue<long>() ?? 0));
    }

    private Control BuildPlugins()
    {
        pluginStatus = Text("", 13, Muted);
        pluginStatus.VerticalAlignment = VerticalAlignment.Center;
        pluginRows = Stack(12);
        pluginRefresh = Button(T("刷新目录"), () => Do(() => ManagePlugin("refresh")), "surface");
        var banner = AdaptivePair(Columns("Auto,*", Icon("plugins", Teal, 22), pluginStatus), pluginRefresh, 520);
        var body = Stack(18, Header(T("插件"), T("按需安装，随时停用或卸载。插件只在使用相关功能时加载。")),
            Card(banner, 14), pluginRows,
            Text(T("规则包只提供域名匹配列表，无法读取网页内容、密码或登录凭据。"), 13, Muted));
        if (liveWeb != null)
            body.Children.Insert(1, Button(T("返回内置网页"), () => SetLiveVisible(true), "surface"));
        DrawPlugins();
        if (!pluginBusy && !checkingCatalog)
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
            if (liveWeb is { } browser)
                await LoadWebFilters(browser);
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
        pluginRows.IsEnabled = !pluginBusy;
        pluginRefresh.IsEnabled = !pluginBusy && !checkingCatalog;
        pluginStatus.Text = pluginBusy ? T("正在处理…")
            : checkingCatalog ? T("正在校验插件目录…")
            : pluginCatalog == null ? T("插件目录暂不可用。")
            : pluginCatalog["offline"]?.GetValue<bool>() == true
                ? T("未能验证在线目录，正在使用本地已签名目录。")
                : T("GitHub 官方目录 · 已验签 · 第 {0} 版", Str(pluginCatalog, "revision"));
        pluginRows.Children.Clear();
        if (pluginBusy || checkingCatalog && pluginCatalog == null)
            pluginRows.Children.Add(Waiting(T("正在处理…")));
        foreach (var item in pluginCatalog?["entries"]?.AsArray() ?? [])
        {
            var manifest = item!["manifest"];
            string id = Str(manifest, "id"), installed = Str(item, "installed");
            bool compatible = item["compatible"]!.GetValue<bool>(), enabled = item["enabled"]!.GetValue<bool>();
            bool damaged = item["damaged"]!.GetValue<bool>();
            var description = id switch
            {
                "adblock" => T("在内置网页中拦截来自已知广告服务的请求。"),
                "metrics" => T("减少第三方统计、访问分析和会话记录请求。"),
                _ => T("内置网页的可选域名过滤规则。")
            };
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
            if (Str(item, "previous") is { Length: > 0 } previous)
                Add(T("回退到 {0}", previous), "rollback");
            if (installed != "" || damaged)
                Add(T("卸载"), "remove", "flat");
            string detail = $"v{Str(manifest, "version")}   ·   {Bytes(manifest!["size"]!.GetValue<long>())}   ·   Windows   ·   UFD ≥ {Str(manifest, "minimum")}";
            var info = Stack(6, Text("HyperShield Web  ·  " + Str(manifest, "name"), 18, Ink, true),
                Text(description, 14, Muted), Text(detail, 12, Muted));
            var head = Columns("Auto,*", IconWell(id == "metrics" ? "pulse" : "shield", size: 46), info);
            pluginRows.Children.Add(Card(Stack(14, head, Divider(),
                AdaptivePair(Text(state, 14, Teal, true), actions, 570, 130)), 20));
        }
        if (!pluginBusy)
            RevealRows(pluginRows);
    }

    private async Task LoadWebFilters(LiveWebControl browser)
    {
        int ticket = ++filterRequest;
        var data = await core.Call("web-plugins", new {action = "rules"});
        if (ticket == filterRequest && liveWeb == browser)
            browser.SetFilters(new WebFilters(data));
    }
}
