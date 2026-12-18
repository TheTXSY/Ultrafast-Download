using System.Globalization;
using System.Text.Json.Nodes;
using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Controls.Primitives;
using Avalonia.Input;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Media.Imaging;
using static Ufd.Desktop.Design;

namespace Ufd.Desktop;

public partial class MainWindow
{
    private readonly record struct Selection(int Part, PixelRect? Area, int Start = 0, int End = 0, int Characters = 0, int Page = 0)
    {
        public string Summary => Area is { } r ? $"PNG   {r.Width} × {r.Height}" : "TXT   " + T("{0} 个字符", Characters);
        public object Action => new
        {
            kind = "excerpt",
            part = Part,
            selection = Area is { } r
                ? (object)new { @as = "picture", x = r.X, y = r.Y, width = r.Width, height = r.Height }
                : new { @as = "text", page = Page, start = Start, end = End }
        };
    }

    private sealed class DocumentEditor : IFocusEditor
    {
        private readonly MainWindow host;
        private readonly MaterialSet item;
        private readonly MaterialSet? previous;
        private readonly ComboBox parts = new() { HorizontalAlignment = HorizontalAlignment.Stretch, MaxDropDownHeight = 260 };
        private readonly ComboBox pages = new() { MinWidth = 92, MaxDropDownHeight = 230 };
        private readonly TextBlock info = Text("", 13, Muted), summary = Text("", 14, Teal, true),
            ratio = Text("1×", 13, Teal, true), matches = Text("", 12, Muted);
        private readonly TextBox reader = new()
        {
            Classes = { "reader" },
            IsReadOnly = true, AcceptsReturn = true, TextWrapping = TextWrapping.Wrap,
            IsInactiveSelectionHighlightEnabled = true, SelectionBrush = Brush.Parse("#B5E3D9"),
            SelectionForegroundBrush = Ink, FontSize = 16, Foreground = Ink, Padding = new Thickness(18, 15),
            VerticalContentAlignment = VerticalAlignment.Top, Height = 372
        };
        private readonly TextBox search = new() { PlaceholderText = T("在本页查找"), MaxLength = 256 };
        private readonly FocusCrop crop = new();
        private readonly Control navigation, pictureTools, textTools, pagination;
        private readonly ContentControl stage = new() { HorizontalContentAlignment = HorizontalAlignment.Stretch };
        private readonly Button prior, next, smaller, larger, put, save, original, findPrev, findNext;
        private readonly Button pageBack, pageNext;
        private readonly Dictionary<(int, int), Selection> choices = [];
        private readonly Dictionary<int, int> lastPage = [];
        private readonly List<int> results = [];
        private string[] names = [];
        private int[] characters = [];
        private string digest = "";
        private long visit;
        private int ticket, index = -1, match = -1, leaf;
        private bool closed, saving, loading, picture, settingPage;
        public Control Root { get; }
        public Control Tray { get; }
        private bool Active => !closed && !host.closing && host.editor == this;

        public DocumentEditor(MainWindow host, MaterialSet item, MaterialSet? previous)
        {
            this.host = host;
            this.item = item;
            this.previous = previous;
            if (item.Excerpt is { } saved)
            {
                choices[(saved.Part, saved.Page)] = saved;
                lastPage[saved.Part] = saved.Page;
            }
            var back = Glyph(T("返回"), "back", Back);
            var name = Text(item.Title, 14, Muted);
            name.MaxLines = 1;
            name.TextTrimming = TextTrimming.CharacterEllipsis;
            ToolTip.SetTip(name, item.Title);
            var retry = Glyph(T("重新载入"), "refresh", Start);
            var heading = Columns("Auto,Auto,*,Auto", back, Heading("In Focus", 27), name, retry);
            heading.ColumnSpacing = 14;

            prior = Glyph(T("上一项"), "previous", () => Step(-1));
            next = Glyph(T("下一项"), "next", () => Step(1));
            AutomationProperties.SetName(parts, T("选择页面或文件"));
            parts.SelectionChanged += (_, _) =>
            {
                if (!settingPage && parts.SelectedIndex >= 0 && parts.SelectedIndex != index)
                    host.Do(() => LoadPart(parts.SelectedIndex));
            };
            navigation = Columns("Auto,*,Auto", prior, parts, next);
            navigation.IsVisible = false;
            pageBack = Glyph(T("上一页"), "previous", () => --pages.SelectedIndex);
            pageNext = Glyph(T("下一页"), "next", () => ++pages.SelectedIndex);
            AutomationProperties.SetName(pages, T("正文页码"));
            pages.SelectionChanged += (_, _) =>
            {
                if (!settingPage && pages.SelectedIndex >= 0 && pages.SelectedIndex != leaf)
                    host.Do(() => LoadPart(index, pages.SelectedIndex));
            };
            pagination = Row(1, pageBack, pages, pageNext);
            pagination.IsVisible = false;

            var reset = Glyph(T("使用整张图片"), "resetCrop", () => crop.Preset(0, 0));
            var choicesBar = Row(2, reset);
            foreach (var (w, h) in new[] { (1,1), (4,3), (16,9), (9,16) })
            {
                var b = Button($"{w}:{h}", () => crop.Preset(w,h), "flat");
                b.Padding = new Thickness(10, 6);
                b.MinHeight = 34;
                choicesBar.Children.Add(b);
            }
            var presets = SegmentStrip(choicesBar);
            smaller = Glyph(T("缩小画面"), "min", () => crop.SetZoom(crop.Zoom / 1.4));
            larger = Glyph(T("放大画面"), "add", () => crop.SetZoom(crop.Zoom * 1.4));
            ratio.MinWidth = 42;
            ratio.TextAlignment = TextAlignment.Center;
            var fit = Glyph(T("适应窗口"), "fitAll", () => crop.SetZoom(1));
            var magnification = Row(0, smaller, ratio, larger, fit);
            magnification.HorizontalAlignment = HorizontalAlignment.Right;
            pictureTools = AdaptivePair(presets, magnification, 374);
            pictureTools.SizeChanged += (_, e) => ratio.IsVisible = e.NewSize.Width >= 420;
            pictureTools.IsVisible = false;
            crop.Changed += Refresh;
            AutomationProperties.SetName(search, T("在本页查找"));
            AutomationProperties.SetName(reader, T("正文"));
            ScrollViewer.SetVerticalScrollBarVisibility(reader, ScrollBarVisibility.Auto);
            reader.PropertyChanged += (_, e) =>
            {
                if (e.Property == TextBox.SelectionStartProperty || e.Property == TextBox.SelectionEndProperty)
                    Refresh();
            };
            var all = Button(T("全选文字"), () => { reader.Focus(); reader.SelectAll(); }, "task");
            findPrev = Glyph(T("上一处"), "previous", () => Find(-1));
            findNext = Glyph(T("下一处"), "next", () => Find(1));
            search.TextChanged += (_, _) => Search();
            search.KeyDown += (_, e) =>
            {
                if (e.Key == Key.Enter) { Find(e.KeyModifiers.HasFlag(KeyModifiers.Shift) ? -1 : 1); e.Handled = true; }
            };
            matches.MaxLines = 1;
            var textActions = Row(2, matches, findPrev, findNext, all);
            textActions.HorizontalAlignment = HorizontalAlignment.Right;
            textTools = AdaptivePair(search, textActions, 365);
            textTools.SizeChanged += (_, e) => matches.IsVisible = e.NewSize.Width >= 440;
            textTools.IsVisible = false;
            info.MaxLines = 3;
            AutomationProperties.SetLiveSetting(info, AutomationLiveSetting.Polite);
            var body = Stack(10, navigation, pictureTools, textTools, stage, Columns("*,Auto", info, pagination));
            Root = Stack(10, heading, Card(body, 14));
            Root.KeyDown += (_, e) =>
            {
                var command = OperatingSystem.IsMacOS() ? KeyModifiers.Meta : KeyModifiers.Control;
                if (e.Key == Key.F && e.KeyModifiers.HasFlag(command) && textTools.IsVisible)
                {
                    search.Focus();
                    search.SelectAll();
                    e.Handled = true;
                }
            };

            string label = previous == null ? T("加入素材篮") : T("更新素材篮");
            put = Button(label, () => Save(toBasket:true), "task");
            save = Button(T("保存选区"), () => Save(toBasket:false), "primary");
            save.MinHeight = 42;
            original = Button(T("保存原文件"), () => host.Do(SaveOriginal), "flat");
            ToolTip.SetTip(put, label);
            ToolTip.SetTip(original, T("保存原文件"));
            summary.MaxLines = 1;
            summary.TextTrimming = TextTrimming.CharacterEllipsis;
            var tray = Columns("*,Auto,Auto,Auto", summary, original, put, save);
            tray.ColumnSpacing = 6;
            tray.SizeChanged += (_, e) =>
            {
                bool compact = e.NewSize.Width < (Language == DefaultLanguage ? 570 : 730);
                original.Content = compact ? Icon("download") : T("保存原文件");
                put.Content = compact ? Icon("tray") : label;
                put.Padding = original.Padding = compact ? new Thickness(8, 6) : new Thickness(14, 8);
                save.Padding = compact ? new Thickness(12, 7) : new Thickness(20, 8);
            };
            Tray = Card(tray, 9);
            host.Scroll.SizeChanged += Fit;
            Root.SizeChanged += Fit;
            Refresh();
        }

        private void Fit(object? _, SizeChangedEventArgs args)
        {
            if (!Active || loading || stage.Content != crop && stage.Content != reader) return;
            // The available height already accounts for installation and
            // notice strips. Measure wrapped hints, toolbars and page picker.
            double chrome = Root.Bounds.Height - stage.Bounds.Height;
            if (chrome <= 0 || stage.Bounds.Height <= 0) return;
            double height = host.Scroll.Bounds.Height - host.PageHost.Margin.Top - host.PageHost.Margin.Bottom - chrome;
            reader.Height = crop.Height = Math.Clamp(Math.Floor(height) - 2, 130, 920);
        }

        public void Start() => host.Do(Load);

        private void Back()
        {
            if (item.SourceJob != null) host.Navigate(0);
            else host.ShowBasket(previous != null);
        }

        private void ClearPage()
        {
            loading = true;
            pictureTools.IsVisible = textTools.IsVisible = pagination.IsVisible = false;
            stage.Content = host.Waiting(T("正在载入…"));
            crop.SetImage(null);
            reader.Text = "";
            characters = [];
            search.Text = "";
            info.Text = T("正在检查素材…");
            summary.Text = "";
            Refresh();
        }

        private async Task Load()
        {
            if (!Active || saving) return;
            Remember();
            int current = ++ticket;
            long id = visit = ++host.nextVisit;
            navigation.IsVisible = false;
            ClearPage();
            try
            {
                var data = await host.core.Call("focus-document", new { visit = id, asset = item.Asset, page = item.Origin, task = item.SourceJob, host.local });
                if (!Active || current != ticket || data == null) return;
                var sha = Str(data, "sha256");
                if (sha.Length != 64) throw new IOException(T("文件缺少完整性记录"));
                if (digest.Length > 0 && digest != sha)
                {
                    choices.Clear();
                    lastPage.Clear();
                }
                digest = sha;
                names = data["parts"]!.AsArray().Select((n, i) => PartLabel(n?.ToString() ?? "", i)).ToArray();
                if (names.Length == 0) throw new IOException(T("没有找到可预览的图片或文字。"));
                int target = Math.Clamp(index >= 0 ? index : item.Excerpt?.Part ?? 0, 0, names.Length - 1);
                settingPage = true;
                parts.ItemsSource = names.Select((part, i) => $"{i+1} / {names.Length}    {part}".TrimEnd()).ToArray();
                parts.SelectedIndex = target;
                settingPage = false;
                navigation.IsVisible = names.Length > 1;
                await LoadPart(target);
            }
            catch (Exception error) { if (Active && current == ticket) Failure(error); }
        }

        private string PartLabel(string name, int i)
        {
            var extension = Path.GetExtension(item.Title).ToLowerInvariant();
            if (extension is ".ora" or ".kra" or ".sketch")
            {
                if (name == "mergedimage.png") return T("合成图");
                if (name is "preview.png" or "previews/preview.png") return T("画布预览");
            }
            if (extension is ".pptx" or ".ppsx" or ".potx" or ".docx" or ".dotx" or ".xlsx" or ".xltx"
                or ".odt" or ".ods" or ".odp" or ".odg" or ".epub")
            {
                if (name is "word/document.xml" or "content.xml") return T("正文");
                if (name.StartsWith("ppt/slides/slide",StringComparison.Ordinal)) return T("幻灯片 {0}", i+1);
                if (name.StartsWith("xl/worksheets/sheet",StringComparison.Ordinal)) return T("工作表 {0}", i+1);
                if (MaterialTypes.StaticKind(name) == "image") return T("内嵌图片 · {0}", Path.GetFileName(name));
                if (extension == ".epub") return Path.GetFileName(name);
            }
            if (extension is ".ttc" or ".otc") return T("字体样张 {0}", i+1);
            return name;
        }

        private void Step(int step)
        {
            int i = parts.SelectedIndex + step;
            if (!saving && i >= 0 && i < names.Length) parts.SelectedIndex = i;
        }

        private void Remember()
        {
            if (loading || index < 0) return;
            lastPage[index] = leaf;
            if (Current() is { } selected) choices[(index, leaf)] = selected;
        }

        private async Task LoadPart(int number, int? textPage = null)
        {
            if (!Active || (uint)number >= names.Length) return;
            Remember();
            int current = ++ticket;
            index = number;
            leaf = textPage ?? lastPage.GetValueOrDefault(number);
            ClearPage();
            try
            {
                await Task.Delay(80);
                if (!Active || current != ticket) return;
                var result = await host.core.Call("focus-page", new { visit, part = number, textPage = leaf, revision = current });
                if (!Active || current != ticket || result == null) return;
                bool restore = choices.TryGetValue((number, leaf), out var saved);
                picture = result["image"] is { };
                if (picture)
                {
                    var bytes = result["image"]!.GetValue<string>();
                    var bitmap = await Task.Run(() =>
                    {
                        using var stream = new MemoryStream(Convert.FromBase64String(bytes), writable:false);
                        return new Bitmap(stream);
                    });
                    if (!Active || current != ticket) { bitmap.Dispose(); return; }
                    crop.SetImage(bitmap, result["width"]!.GetValue<int>(), result["height"]!.GetValue<int>(),
                        restore ? saved.Area : null);
                    stage.Content = crop;
                    pictureTools.IsVisible = true;
                    string note = Path.GetExtension(item.Title).ToLowerInvariant() switch
                    {
                        ".ttf" or ".otf" or ".ttc" or ".otc" or ".woff" or ".woff2" => T("字体样张 · 未安装字体"),
                        ".gif" or ".apng" or ".webp" => T("静态首帧"),
                        _ => ""
                    };
                    info.Text = (note == "" ? "" : note + "    ") + T("拖动框选，方向键微调。滚轮缩放，中键平移。");
                }
                else
                {
                    reader.Text = Str(result, "text");
                    characters = StringInfo.ParseCombiningCharacters(reader.Text);
                    int count = result["pages"]?.GetValue<int>() ?? 1;
                    if (count > 1)
                    {
                        settingPage = true;
                        pages.ItemsSource = Enumerable.Range(1, count).Select(i => $"{i} / {count}").ToArray();
                        pages.SelectedIndex = leaf;
                        settingPage = false;
                        pagination.IsVisible = true;
                    }
                    reader.SelectionStart = reader.SelectionEnd = 0;
                    if (restore && saved.Area == null && saved.End <= reader.Text!.Length)
                        Select(saved.Start, saved.End);
                    stage.Content = reader;
                    textTools.IsVisible = true;
                    info.Text = string.IsNullOrEmpty(reader.Text) ? T("这一项没有可摘取的文字，可切换其他页面或图片。")
                        : T("划选要摘取的文字，也可以保存本页全文。");
                }
                loading = false;
                Search();
                Refresh();
                host.Reveal((Control)stage.Content!, 4);
            }
            catch (Exception error) { if (Active && current == ticket) Failure(error); }
        }

        private void Failure(Exception error)
        {
            loading = false;
            stage.Content = Text(EngineMessage(error.Message), 15, Ink, true);
            info.Text = T("可以切换其他内容、重新载入或保存原文件。");
            Refresh();
        }

        private void Select(int start, int end)
        {
            reader.CaretIndex = end;
            reader.SelectionStart = start;
            reader.SelectionEnd = end;
        }

        private void Search()
        {
            results.Clear();
            match = -1;
            if (!textTools.IsVisible || reader.Text is not { } body || string.IsNullOrEmpty(search.Text))
            {
                matches.Text = "";
                findNext.IsEnabled = findPrev.IsEnabled = false;
                Refresh();
                return;
            }
            string word = search.Text;
            int offset = 0;
            while ((offset = body.IndexOf(word, offset, StringComparison.OrdinalIgnoreCase)) >= 0)
            {
                results.Add(offset);
                offset += word.Length;
            }
            findNext.IsEnabled = findPrev.IsEnabled = results.Count > 1;
            if (results.Count > 0) Find(1);
            else { matches.Text = T("无结果"); Select(0, 0); }
            Refresh();
        }

        private void Find(int direction)
        {
            if (results.Count == 0) return;
            match = (match + direction + results.Count) % results.Count;
            int start = results[match];
            Select(start, start + (search.Text?.Length ?? 0));
            matches.Text = $"{match+1} / {results.Count}";
        }

        private Selection? Current()
        {
            if (loading || index < 0 || digest.Length != 64) return null;
            if (stage.Content == crop && crop.SourceWidth > 0) return new(index, crop.Region);
            if (stage.Content != reader || reader.Text is not { Length: > 0 } text) return null;
            int a = Math.Min(reader.SelectionStart, reader.SelectionEnd);
            int b = Math.Max(reader.SelectionStart, reader.SelectionEnd);
            if (a == b)
            {
                if (!string.IsNullOrEmpty(search.Text)) return null;
                (a, b) = (0, text.Length);
            }
            if (a < 0 || b > text.Length) return null;
            int first = Array.BinarySearch(characters, a), last = Array.BinarySearch(characters, b);
            if (first < 0) first = ~first - 1;
            if (last < 0) last = ~last;
            if (first < 0 || first >= last) return null;
            return new(index, null, characters[first], last < characters.Length ? characters[last] : text.Length, last-first, leaf);
        }

        private void Refresh()
        {
            if (closed) return;
            var selected = Current();
            save.IsEnabled = put.IsEnabled = selected.HasValue && !saving;
            original.IsEnabled = !saving;
            prior.IsEnabled = index > 0 && !saving;
            next.IsEnabled = index < names.Length - 1 && !saving;
            parts.IsEnabled = !saving;
            pages.IsEnabled = !saving;
            pageBack.IsEnabled = leaf > 0 && !saving;
            pageNext.IsEnabled = leaf + 1 < pages.ItemCount && !saving;
            larger.IsEnabled = crop.Zoom < 8;
            smaller.IsEnabled = crop.Zoom > 1;
            ratio.Text = T("{0:0.##}×", crop.Zoom);
            string label = selected is { Area: null } && reader.SelectionStart == reader.SelectionEnd
                ? T("保存本页") : T("保存选区");
            save.Content = label;
            AutomationProperties.SetName(save, label);
            summary.Text = selected?.Summary ?? "";
            ToolTip.SetTip(summary, summary.Text);
        }

        private void Save(bool toBasket)
        {
            if (!Active || saving || Current() is not { } selected) return;
            var copy = item.Copy();
            copy.SourceJob = null;
            copy.Asset["sha256"] = digest;
            copy.Excerpt = selected;
            copy.Format = picture ? "picture" : "text";
            copy.PartName = names.Length > 1 ? $"{index + 1} / {names.Length}   {names[index]}".TrimEnd() : "";
            if (pagination.IsVisible) copy.PartName = (copy.PartName + "   " + T("第 {0} 页", leaf+1)).TrimStart();
            if (toBasket)
            {
                if (!host.StoreMaterial(copy, previous)) { host.Alert(T("素材已在篮中，或素材篮已满。")); return; }
                host.ShowBasket(true);
            }
            else host.Do(() => Submit(copy));
        }

        private async Task Submit(MaterialSet copy)
        {
            saving = true;
            Refresh();
            try
            {
                await host.QueueMaterial(copy);
                if (previous != null) host.basket.Remove(previous);
                if (!Active) return;
                Back();
                host.Alert(T("已加入下载队列。"), false, true);
            }
            finally { saving = false; Refresh(); }
        }

        private async Task SaveOriginal()
        {
            if (!Active || saving) return;
            saving = true;
            Refresh();
            try
            {
                await host.Download(item.Asset, origin:item.Origin);
                if (Active) host.Alert(T("已加入下载队列。"), false, true);
            }
            finally { saving = false; Refresh(); }
        }

        public void Dispose()
        {
            if (closed) return;
            closed = true;
            ++ticket;
            host.Scroll.SizeChanged -= Fit;
            Root.SizeChanged -= Fit;
            crop.SetImage(null);
            if (visit != 0 && !host.closing)
                host.Do(() => host.core.Call("focus-close", new { visit }));
        }
    }
}
