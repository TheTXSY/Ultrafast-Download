using System.Text.Json.Nodes;
using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Threading;
using static Ufd.Desktop.Design;

namespace Ufd.Desktop;

public partial class MainWindow
{
    // Keep signed links in memory only. Each entry owns a snapshot from its own
    // page, independent of the currently open tab and its numbered checkboxes.
    private sealed class MaterialSet(JsonNode asset, string? origin, JsonNode[] captions)
    {
        public JsonNode Asset { get; private set; } = asset;
        public readonly string? Origin = origin;
        public readonly JsonNode[] Captions = captions;
        public JsonNode? Subtitle;
        public string Format = "original";
        public string Name = "", Collection = "";
        public int QueuedCuts;
        public TimeCut[] Cuts = [];
        public Selection? Excerpt;
        public string PartName = "";
        public string? SourceJob, LiveTask;
        public bool Selected = true;
        public string? Failure;
        public MaterialSet Copy()
        {
            var copy = (MaterialSet)MemberwiseClone();
            copy.Asset = Asset.DeepClone();
            return copy;
        }
        public bool IsAudio => Str(Asset, "kind") == "audio";
        public bool IsTranscript => IsSidecar(Asset);
        public bool IsDocument => !IsTranscript && CanFocusDocument(Asset);
        public bool Editable => IsTranscript || IsDocument || Str(Asset, "kind") is "video" or "playlist" or "audio";
        public string Title => Str(Asset, "title");
        public bool SameAs(MaterialSet other) =>
            MaterialIdentity(Asset) == MaterialIdentity(other.Asset) && Format == other.Format &&
            (Format != "subtitles" || Str(Subtitle, "url") == Str(other.Subtitle, "url")) &&
            Excerpt == other.Excerpt && Cuts.SequenceEqual(other.Cuts);
    }

    private static bool IsSidecar(JsonNode? a)
    {
        if (Str(a, "kind") != "file") return false;
        var ext = Uri.TryCreate(Str(a, "url"), UriKind.Absolute, out var uri)
            ? Path.GetExtension(uri.AbsolutePath).ToLowerInvariant() : "";
        if (ext is ".sub" or ".smi" or ".sami" or ".idx" or ".sup" or ".scc" or ".mks") return false;
        return Str(a?["context"], "role") == "subtitles" || MaterialTypes.Captions.Contains(ext)
            || MaterialTypes.Captions.Contains(Path.GetExtension(Str(a, "title")));
    }

    private MaterialSet Snapshot(JsonNode asset, string? mode = null)
    {
        if (IsSidecar(asset))
            return new MaterialSet(asset.DeepClone(), WebAddress(source)?.AbsoluteUri, [asset.DeepClone()]);
        string player = Str(asset["context"], "player");
        var captions = discovery?["assets"]?.AsArray().OfType<JsonObject>()
            .Where(a => IsSidecar(a) && (player == "" || Str(a["context"], "player") is "" || Str(a["context"], "player") == player))
            .Take(24).Select(a => a.DeepClone()).ToArray() ?? [];
        return new MaterialSet(asset.DeepClone(), WebAddress(source)?.AbsoluteUri, captions)
        {
            Format = mode == "original-audio" ? mode : "original"
        };
    }

    private const int BasketLimit = 256;
    private readonly List<MaterialSet> basket = [];
    private bool viewingBasket, savingBasket;
    private Button? collectSelection, openBasket;

    private void RefreshBasketControls()
    {
        if (openBasket != null)
        {
            openBasket.Content = PageHost.Bounds.Width < (Language == DefaultLanguage ? 495 : 585)
                ? Row(5, Icon("tray"), Text(basket.Count.ToString(), 13, Teal, true))
                : Row(7, Icon("tray"), Text(T("素材篮 · {0}", basket.Count), 14, Teal, true));
            AutomationProperties.SetName(openBasket, T("素材篮"));
        }
        if (collectSelection != null)
            collectSelection.IsEnabled = chosen.Count > 0 && !submitting && !savingBasket;
    }

    private bool StoreMaterial(MaterialSet item, MaterialSet? previous = null)
    {
        if (savingBasket) return false;
        int index = previous == null ? -1 : basket.IndexOf(previous);
        if (basket.Any(b => b != previous && b.SameAs(item))) return false;
        if (index >= 0) basket[index] = item;
        else if (basket.Count < BasketLimit) basket.Add(item);
        else return false;
        RefreshBasketControls();
        return true;
    }

    private void CollectSelection()
    {
        if (savingBasket || discovery?["assets"] is not JsonArray assets) return;
        int added = 0, duplicate = 0;
        foreach (int index in chosen.Order().ToArray())
        {
            if ((uint)index >= assets.Count) continue;
            var mode = visualFormats.GetValueOrDefault(index);
            if (mode == "clip") continue;
            if (basket.Count >= BasketLimit) break;
            if (StoreMaterial(Snapshot(assets[index]!, mode))) added++;
            else duplicate++;
            chosen.Remove(index);
            visualFormats.Remove(index);
        }
        SyncChecks();
        if (basket.Count >= BasketLimit && chosen.Count > 0)
            Alert(T("素材篮最多容纳 {0} 项，未加入的素材仍保持勾选。", BasketLimit));
        else if (chosen.Order().FirstOrDefault(i => visualFormats.GetValueOrDefault(i) == "clip", -1) is int clip && clip >= 0)
            OpenClip(assets[clip]!, clip);
        else if (added + duplicate > 0)
        {
            if (openBasket != null) Reveal(openBasket, 3);
            Alert(duplicate > 0 ? T("已加入 {0} 项，跳过 {1} 项重复素材。", added, duplicate) : T("已加入素材篮 · {0}", added), false);
        }
    }

    private void ShowBasket(bool value)
    {
        ReleaseClip();
        viewingBasket = value;
        SetNotice(false, animate: false);
        Scroll.Offset = default;
        PageHost.Content = BuildAssets();
        Reveal((Control)PageHost.Content, 7, horizontal: true);
    }

    private static string ExportName(string format) => format switch
    {
        "video" => T("视频 MP4"), "audio" => T("音频 MP3"), "frame" => T("截图 PNG"),
        "gif" => T("动图 GIF"), "subtitles" => T("字幕 SRT"),
        "original-audio" => T("原声"), _ => T("原文件")
    };

    private Control BuildBasket()
    {
        var back = Button(T("返回素材"), () => ShowBasket(false), "flat");
        back.Content = Row(7, Icon("back"), Text(T("返回素材"), 14, Teal));
        var heading = Heading(T("素材篮"), 28);
        var list = Stack(0);
        var submit = Button(T("下载所选"), () => Do(() => SubmitBasket()), "primary");
        var all = Button(T("全选"), () =>
        {
            bool next = !basket.All(b => b.Selected);
            foreach (var item in basket) item.Selected = next;
            ShowBasket(true);
        }, "flat");
        void Count()
        {
            int n = basket.Count(b => b.Selected);
            all.Content = basket.Count > 0 && n == basket.Count ? T("取消全选") : T("全选");
            submit.Content = savingBasket ? T("正在加入…") : T("下载所选 · {0}", n);
            submit.IsEnabled = n != 0 && !savingBasket;
            all.IsEnabled = basket.Count > 0 && !savingBasket;
        }
        Count();
        var intro = Stack(5, AdaptivePair(heading, back, 370),
            Text(T("退出前可保存到工作空间。移除素材不会删除文件。"), 13, Muted), WorkspaceTools());
        if (basket.Any(item => item.Failure != null))
            intro.Children.Add(Button(T("仅重试失败项"), () => Do(() => SubmitBasket(true)), "task"));
        if (basket.Any(item => item.Format == "audio" || item.Cuts.Length > 0) && !Capability("processing"))
            intro.Children.Add(MediaInstallPanel("processing"));
        if (basket.Count == 0)
        {
            var hint = Text(T("在素材列表中勾选后，点击「加入素材篮」。"), 15, Muted);
            hint.TextAlignment = TextAlignment.Center;
            var empty = Stack(18, new EmptyMark(true), hint);
            empty.Margin = new Thickness(0, 48);
            return Stack(16, intro, Card(empty));
        }
        foreach (var item in basket)
        {
            var check = new CheckBox { IsChecked = item.Selected, Classes = { "surface", "asset" } };
            AutomationProperties.SetName(check, item.Title);
            check.IsCheckedChanged += (_, _) => { item.Selected = check.IsChecked == true; Count(); };
            var name = Text(item.Title, 15, Ink, true);
            name.MaxLines = 1;
            name.TextTrimming = TextTrimming.CharacterEllipsis;
            var host = WebAddress(item.Origin)?.Host ?? WebAddress(Str(item.Asset, "url"))?.Host ?? T("本地素材");
            string format = ExportName(item.Format);
            if (item.Excerpt is { } excerpt)
                format = excerpt.Summary + (item.PartName.Length == 0 ? "" : "   ·   " + item.PartName);
            if (item.Cuts.Length > 0) format += "   ·   " + T("{0} 个片段", item.Cuts.Length);
            check.Content = Stack(3, name, Text(host + "   ·   " + format, 12, Muted));
            ToolTip.SetTip(check, item.Title);
            string editLabel = item.IsDocument ? "In Focus" : item.Editable ? T("预览与剪辑") : T("素材预览");
            var edit = Button(editLabel, () =>
            {
                if (item.Editable) OpenEditor(item.Copy(), null, item);
                else Do(() => PreviewAsset(item));
            }, "task");
            edit.IsVisible = item.Editable || CanSample(item.Asset);
            var remove = Button(T("从素材篮移除"), () => { basket.Remove(item); ShowBasket(true); }, "flat");
            SetGlyph(remove, "close", T("从素材篮移除"));
            var action = Row(6, edit, remove);
            var title = Columns("*,Auto", check, action);
            var filename = new TextBox { Text = item.Name, MaxLength = 110, PlaceholderText = T("文件名（保留原扩展名）") };
            var group = new TextBox { Text = item.Collection, MaxLength = 64, PlaceholderText = T("分类子文件夹") };
            AutomationProperties.SetName(filename, T("自定义文件名"));
            AutomationProperties.SetName(group, T("分类子文件夹"));
            filename.TextChanged += (_, _) => item.Name = filename.Text?.Trim() ?? "";
            group.TextChanged += (_, _) => item.Collection = group.Text?.Trim() ?? "";
            var fields = Columns("3*,2*", filename, group);
            var line = Stack(7, title, fields);
            if (item.Failure is { } reason) line.Children.Add(Failure(reason,item.Origin));
            line.Margin = new Thickness(0, 9, 0, 14);
            line.SizeChanged += (_, e) =>
            {
                bool small = e.NewSize.Width < 570;
                name.MaxLines = small ? 2 : 1;
                fields.Margin = new Thickness(small ? 0 : 42, 0, small ? 0 : 44, 0);
                edit.Content = small ? Icon(item.Editable ? "crop" : "preview") : editLabel;
                ToolTip.SetTip(edit, editLabel);
            };
            if (list.Children.Count > 0) list.Children.Add(Divider());
            list.Children.Add(line);
        }
        list.IsEnabled = !savingBasket;
        var tray = Card(Columns("Auto,*,Auto", all, new Border(), submit), 9);
        SelectionTray.Content = tray;
        SelectionTray.IsVisible = true;
        return Stack(12, intro, Card(list, 16));
    }

    private async Task SubmitBasket(bool failedOnly = false)
    {
        if (savingBasket) return;
        savingBasket = true;
        var snapshot = basket.Where(b => b.Selected && (!failedOnly || b.Failure != null)).ToArray();
        var pages = new Dictionary<string,Task<JsonArray>>();
        ShowBasket(true);
        int done = 0;
        string? firstError = null;
        try
        {
            foreach (var item in snapshot)
            {
                if (closing) break;
                try
                {
                    var prior = item.Format == "subtitles" && item.Subtitle != null ? item.Subtitle : item.Asset;
                    var input = prior;
                    if (Expired(prior))
                    {
                        string key = item.Origin ?? "";
                        if (!pages.TryGetValue(key, out var lookup)) pages[key] = lookup = RefreshExpired(item.Origin);
                        input = Renewed(prior, await lookup);
                    }
                    await QueueMaterial(item, input);
                    basket.Remove(item);
                    done++;
                }
                catch (Exception error) { item.Failure = EngineMessage(error.Message); firstError ??= item.Failure; }
            }
        }
        finally
        {
            savingBasket = false;
            if (viewingBasket) QueueFlight(SelectionTray, done);
            if (page == 1 && viewingBasket && editor == null) ShowBasket(true);
            RefreshBasketControls();
        }
        Alert(firstError == null ? T("已加入 {0} 项。", done) : T("{0} 项已加入队列，{1} 项失败。{2}", done, snapshot.Length - done, firstError),
            firstError != null, done > 0);
    }

    private async Task QueueMaterial(MaterialSet item, JsonNode? input = null)
    {
        input ??= item.Format == "subtitles" && item.Subtitle != null ? item.Subtitle : item.Asset;
        if (Expired(input)) input = Renewed(input, await RefreshExpired(item.Origin));
        if (item.Excerpt is { } excerpt)
        {
            await Download(input, excerpt.Action, item.Origin, item.Name, item.Collection);
            return;
        }
        if (item.Cuts.Length == 0)
        {
            await Download(input, item.Format == "original-audio" ? new { kind = item.Format } : null,
                item.Origin, item.Name, item.Collection);
            return;
        }
        var original = item.Cuts;
        for (int i = 0; i < original.Length; ++i)
        {
            var cut = original[i];
            string name = item.Name;
            if (name != "" && (original.Length > 1 || item.QueuedCuts > 0))
            {
                int max = Math.Min(name.Length, 105);
                if (char.IsHighSurrogate(name[max - 1])) --max;
                name = $"{name[..max]}-{item.QueuedCuts + 1:00}";
            }
            await Download(input, new { kind = "focus", start = cut.Start, end = cut.End, format = item.Format },
                item.Origin, name, item.Collection);
            item.Cuts = original[(i + 1)..];
            ++item.QueuedCuts;
        }
    }
}
