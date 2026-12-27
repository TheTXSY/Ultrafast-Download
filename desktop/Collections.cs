using System.Text.Json.Nodes;
using System.Text.RegularExpressions;
using Avalonia.Controls;
using static Ufd.Desktop.Design;

namespace Ufd.Desktop;

public partial class MainWindow
{
    private bool saveCollection, numberCollection, watchCollection;

    // A match never authorizes a download. It keeps an existing checkmark on
    // the same page. A rotated signature must identify exactly one pair of tracks.
    internal static Dictionary<int, int> MatchMaterials(JsonArray previous, JsonArray next)
    {
        static Dictionary<TKey, int> Unique<TKey>(JsonArray items, Func<JsonNode?, TKey> key) where TKey : notnull
        {
            var result = new Dictionary<TKey, int>();
            for (int i = 0; i < items.Count; i++)
            {
                var id = key(items[i]);
                if (!result.TryAdd(id, i)) result[id] = -1;
            }
            return result;
        }
        static string Key(JsonNode? item) => Str(item, "refresh_key");
        var previousExact = Unique(previous, MaterialIdentity);
        var exact = Unique(next, MaterialIdentity);
        var before = Unique(previous, Key);
        var after = Unique(next, Key);
        var found = new Dictionary<int, int>();
        for (int i = 0; i < previous.Count; i++)
        {
            var prior = previous[i];
            var identity = MaterialIdentity(prior);
            if (previousExact[identity] != i) continue;
            if (!exact.TryGetValue(identity, out int j))
            {
                var id = Key(prior);
                if (id.Length == 0 || before[id] != i || !after.TryGetValue(id, out j) || j < 0 ||
                    Str(prior, "title") != Str(next[j], "title")) continue;
            }
            if (j < 0 || Str(prior, "kind") != Str(next[j], "kind")) continue;
            var digest = Str(prior, "sha256");
            if (digest.Length > 0 && !string.Equals(digest, Str(next[j], "sha256"), StringComparison.OrdinalIgnoreCase))
                continue;
            if (prior?["bytes"] != null && next[j]?["bytes"] != null && Str(prior, "bytes") != Str(next[j], "bytes"))
                continue;
            found[i] = j;
        }
        return found;
    }

    internal static int CountCollectionChanges(JsonArray previous, JsonArray next)
    {
        var paired = MatchMaterials(previous, next);
        return next.Count - paired.Values.Distinct().Count() +
            paired.Count(p => Str(previous[p.Key], "sha256").Length == 0 && Str(next[p.Value], "sha256").Length > 0);
    }

    private Control CollectionWatch(Uri url, JsonArray assets)
    {
        var check = new Avalonia.Threading.DispatcherTimer { Interval = TimeSpan.FromMinutes(15) };
        var status = Text("", 12, Muted);
        var refresh = Button(T("刷新合集"), () => Do(() => Inspect(false, false, url.AbsoluteUri)), "task");
        bool busy = false;
        int generation = 0;
        async Task Check()
        {
            if (busy || closing || !watchCollection || !saveCollection || page != 1 || resolving ||
                submitting || WindowState == WindowState.Minimized || discovery?["assets"] != assets) return;
            busy = true;
            int ticket = generation;
            status.Text = T("正在检查合集…");
            try
            {
                var result = await core.Call("collection-check", new { url = url.AbsoluteUri });
                if (ticket != generation || !watchCollection || result?["assets"] is not JsonArray list) return;
                var count = CountCollectionChanges(assets, list);
                status.Text = count != 0 ? T("有 {0} 项新增或变更，点击刷新", count) : T("暂未发现新增或变更");
            }
            catch (IOException) { if (generation == ticket) status.Text = T("本次检查失败，可手动刷新"); }
            finally { busy = false; }
        }
        check.Tick += (_, _) => Do(Check);
        var toggle = Toggle(T("在此页每 15 分钟检查更新"), watchCollection, enabled =>
        {
            ++generation;
            watchCollection = enabled;
            status.Text = "";
            if (enabled) { check.Start(); Do(Check); } else check.Stop();
        });
        var panel = Stack(5, AdaptivePair(toggle, refresh, 500), status);
        panel.AttachedToVisualTree += (_, _) => { if (watchCollection) check.Start(); };
        panel.DetachedFromVisualTree += (_, _) => { ++generation; check.Stop(); };
        return panel;
    }

    private string collectionName = "";
    private Action? updateCollection;

    private static readonly Regex ShardName = new(
        @"^(?<model>.+)-(?<part>[0-9]{1,6})-of-(?<count>[0-9]{1,6})(?<ext>\.(?:safetensors|gguf|bin|pt|pth))$",
        RegexOptions.IgnoreCase | RegexOptions.CultureInvariant | RegexOptions.NonBacktracking);

    internal record Shards(string Label, int Count, Dictionary<int, int> Parts);
    internal static (List<Shards> Groups, List<int> Support) IndexModels(JsonArray assets)
    {
        var groups = new Dictionary<(string, string, int), Shards>();
        var support = new List<int>();
        for (int i = 0; i < assets.Count; ++i)
        {
            var asset = assets[i];
            var url = WebAddress(Str(asset, "url"));
            if (url == null) continue;
            var path = url.AbsolutePath;
            var name = Uri.UnescapeDataString(path[(path.LastIndexOf('/') + 1)..]);
            var match = ShardName.Match(name);
            if (!match.Success)
            {
                if (name is "config.json" or "generation_config.json" or "vocab.json" or "merges.txt"
                    or "special_tokens_map.json" or "preprocessor_config.json" or "chat_template.jinja"
                    or "added_tokens.json" or "tokenizer.json" or "tokenizer.model" or "tokenizer_config.json"
                    || name.EndsWith(".index.json", StringComparison.OrdinalIgnoreCase))
                    support.Add(i);
                continue;
            }
            int part = int.Parse(match.Groups["part"].Value);
            int count = int.Parse(match.Groups["count"].Value);
            if (part < 1 || part > count || count < 2) continue;
            string label = match.Groups["model"].Value + match.Groups["ext"].Value;
            string directory = url.GetLeftPart(UriPartial.Authority) + path[..(path.LastIndexOf('/') + 1)];
            var key = (directory, label, count);
            if (!groups.TryGetValue(key, out var group))
                groups.Add(key, group = new Shards(label, count, []));
            group.Parts.TryAdd(part, i);
        }
        return (groups.Values.ToList(), support);
    }

    private Control CollectionOptions(JsonArray assets, MenuItem menu, Button toggle)
    {
        var (groups, support) = IndexModels(assets);
        var folder = new TextBox { Text = collectionName, PlaceholderText = T("合集文件夹"), MaxLength = 64, MinHeight = 38 };
        folder.TextChanged += (_, _) => collectionName = folder.Text?.Trim() ?? "";
        var number = new CheckBox { Content = T("按原始顺序编号"), IsChecked = numberCollection };
        number.IsCheckedChanged += (_, _) => numberCollection = number.IsChecked == true;
        var total = Text("", 13, Teal, true);
        var detail = Stack(9, AdaptivePair(folder, number, 530), total,
            Text(T("保留仓库目录。仅在 SHA-256 一致时跳过已有文件。"), 12, Muted));
        if (!local && WebAddress(source) is { Scheme: "https", Query: "", Fragment: "", IsLoopback: false } url)
            detail.Children.Add(CollectionWatch(url, assets));
        var groupsView = new List<Action>();
        if (groups.Count > 0 || support.Count > 0)
        {
            var modelTools = Actions();
            if (support.Count > 0)
                modelTools.Children.Add(Button(T("选择配套文件"), () => { chosen.UnionWith(support); SyncChecks(); }, "task"));
            detail.Children.Add(AdaptivePair(Text(T("模型与配置"), 14, Ink, true), modelTools, 460));
            detail.Children.Add(Text(T("未编号的模型和配置文件可保留原始引用。"), 12, Muted));
        }
        foreach (var group in groups)
        {
            var indices = group.Parts.Values;
            var button = Button(group.Label, () =>
            {
                if (indices.All(chosen.Contains)) chosen.ExceptWith(indices); else chosen.UnionWith(indices);
                SyncChecks();
            }, "choice");
            var label = Text(group.Label, 13, Teal, true);
            label.MaxLines = 1;
            label.MaxWidth = 255;
            label.TextTrimming = Avalonia.Media.TextTrimming.CharacterEllipsis;
            ToolTip.SetTip(button, group.Label);
            button.Content = label;
            var summary = Text("", 13, Muted);
            detail.Children.Add(AdaptivePair(button, summary, 540));
            groupsView.Add(() =>
            {
                var selected = indices.Count(chosen.Contains);
                SelectChoice(button, selected == indices.Count);
                summary.Text = T("分片 {0}/{1}", selected, group.Count) +
                    (group.Count > indices.Count ? "  ·  " + T("当前列表缺少 {0} 个分片", group.Count - indices.Count)
                       : selected > 0 && selected < group.Count ? "  ·  " + T("未选齐分片") : "");
            });
        }
        if (groups.Count > 0) ToolTip.SetTip(toggle, T("模型与配置") + "  ·  " + groups.Count);
        void Refresh()
        {
            menu.Header = (saveCollection ? "✓  " : "") + T("智能合集");
            detail.IsVisible = saveCollection;
            SelectChoice(toggle, saveCollection);
            if (!saveCollection) return;
            double sum = 0;
            int unknown = 0;
            foreach (var i in chosen)
            {
                if (i < assets.Count && assets[i]?["bytes"] is JsonNode bytes) sum += bytes.GetValue<double>();
                else ++unknown;
            }
            total.Text = T("已选 {0} 项 · 已知大小 {1}", chosen.Count, Bytes(sum)) +
                (unknown == 0 ? "" : "  ·  " + T("另有 {0} 项大小未知", unknown));
            foreach (var update in groupsView) update();
        }
        void Switch()
        {
            saveCollection = !saveCollection;
            Refresh();
            if (saveCollection) Reveal(detail, 5);
        }
        toggle.Click += (_, _) => Switch();
        menu.Click += (_, _) => { Switch(); if (saveCollection) Scroll.Offset = default; };
        updateCollection = Refresh;
        Refresh();
        return detail;
    }

    private void ResetCollection(JsonNode result)
    {
        watchCollection = numberCollection = saveCollection = false;
        string title = Str(result, "title");
        string folder = string.Concat(title.EnumerateRunes().Take(56).Select(r =>
            r.IsAscii && (r.Value < 32 || "\\/:*?\"<>|".Contains((char)r.Value)) ? "_" : r.ToString())).Trim(' ', '.');
        collectionName = folder.Length > 0 ? folder : "UFD";
    }
}
