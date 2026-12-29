using System.Globalization;
using System.Text.Json.Nodes;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Media;
using static Ufd.Desktop.Design;

namespace Ufd.Desktop;

public partial class MainWindow
{
    private readonly Dictionary<int,string> materialErrors = [];
    private readonly HashSet<string> actingOnJobs = [];
    private bool batchBusy;

    internal static bool BatchEligible(string phase, string webpage, string mode) => mode switch
    {
        "pause" => JobRow.IsActive(phase),
        "resume" => phase == "paused" && webpage.Length == 0,
        "retry" => phase == "failed" && webpage.Length == 0,
        _ => false
    };

    private Button BatchMenu()
    {
        var menu = Button(T("批量操作"), () => { }, "flat");
        SetGlyph(menu,"more",T("批量操作"));
        menu.Width = menu.Height = 38;
        var choices = new List<MenuItem>();
        foreach (var (key,name) in new[] { ("pause",T("暂停全部")), ("resume",T("继续已暂停任务")), ("retry",T("仅重试失败项")) })
        {
            var item = new MenuItem { Header = name };
            item.Click += (_,_) => Do(async () =>
            {
                if (batchBusy) return;
                var snapshot = jobs.Values.Where(j => BatchEligible(j.Phase,j.Webpage,key)).ToArray();
                if (snapshot.Length == 0) { Alert(T("没有符合条件的任务。"),false); return; }
                batchBusy = true;
                menu.IsEnabled = false;
                int issued = 0, rejected = 0;
                try
                {
                    foreach (var row in snapshot)
                    {
                        if (closing) break;
                        if (!jobs.ContainsKey(row.Id) || !BatchEligible(row.Phase,row.Webpage,key) || !actingOnJobs.Add(row.Id)) continue;
                        try
                        {
                            await core.Call(key == "pause" ? "pause" : "resume", new { task = row.Id, local, peers });
                            issued++;
                        }
                        catch (Exception e) { rejected++; if (row.HasView) ToolTip.SetTip(row.View, EngineMessage(e.Message)); }
                        finally { actingOnJobs.Remove(row.Id); }
                    }
                    Alert(T("已发送 {0} 项操作，{1} 项未受理。", issued, rejected), rejected > 0);
                }
                finally { batchBusy = false; menu.IsEnabled = true; }
            });
            choices.Add(item);
        }
        var miniItem = new MenuItem { Header = T("迷你悬浮窗") };
        miniItem.Click += (_,_) => ShowMini();
        choices.Add(miniItem);
        menu.Flyout = new MenuFlyout { ItemsSource = choices };
        return menu;
    }

    // Interpret absolute expiry dates only. A short TTL by itself has no time origin.
    internal static bool Expired(string address, long now)
    {
        if (WebAddress(address) is not Uri url || url.Query.Length == 0) return false;
        var query = url.Query[1..].Split('&').Select(x => x.Split('=',2)).Where(p => p.Length == 2)
            .ToLookup(p => p[0],p => Uri.UnescapeDataString(p[1]),StringComparer.OrdinalIgnoreCase);
        foreach (var key in new[] { "expires", "expire", "expiry", "deadline" })
            foreach (var s in query[key])
                if (s.Length is 10 or 13 && long.TryParse(s, NumberStyles.None, CultureInfo.InvariantCulture, out long n)
                    && (s.Length == 13 ? n / 1000 : n) <= now) return true;
        foreach (var prefix in new[]{"X-Amz-","X-Goog-"})
            if (DateTimeOffset.TryParseExact(query[prefix+"Date"].FirstOrDefault(), "yyyyMMdd'T'HHmmss'Z'",
                CultureInfo.InvariantCulture,DateTimeStyles.AssumeUniversal,out var start)
                && uint.TryParse(query[prefix+"Expires"].FirstOrDefault(), out var ttl) && start.ToUnixTimeSeconds()+ttl <= now)
                return true;
        return false;
    }

    private static bool Expired(JsonNode asset)
    {
        long now = DateTimeOffset.UtcNow.ToUnixTimeSeconds();
        return Expired(Str(asset,"url"),now) || Expired(Str(asset,"companion_audio"),now);
    }

    private async Task<JsonArray> RefreshExpired(string? origin)
    {
        if (WebAddress(origin) == null) throw new IOException(T("链接已过期，请返回原网页重新选择。"));
        var response = await core.Call("inspect", new { url = origin, local, fresh = true });
        return response?["page"]?["assets"] as JsonArray ?? [];
    }

    // Reuse a new address only when the exact same track pair can be identified.
    // Do not silently change the file format, cut order or destination.
    private static JsonNode Renewed(JsonNode prior, JsonArray fresh)
    {
        if (!Expired(prior)) return prior;
        var saved = new JsonArray(prior.DeepClone());
        if (MatchMaterials(saved,fresh).TryGetValue(0,out var j) && fresh[j] is JsonNode next && !Expired(next))
            return next;
        throw new IOException(T("链接已过期，请返回原网页重新选择。"));
    }

    private Control Failure(string description, string? origin)
    {
        var message = Text(description,13,Palette.Brush("#914C34"));
        message.TextWrapping = TextWrapping.Wrap;
        var open = Button(T("打开原网页"), () => OpenWeb(origin!), "flat");
        open.IsVisible = WebAddress(origin) != null;
        var box = Card(AdaptivePair(message,open,445),9);
        box.Background = Palette.Brush("#FAEFE5");
        return box;
    }
}
