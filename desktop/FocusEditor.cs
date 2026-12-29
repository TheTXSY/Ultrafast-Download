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
    private void OpenClip(JsonNode asset, int? selectedIndex = null) => OpenEditor(Snapshot(asset), selectedIndex, null);

    private void OpenEditor(MaterialSet item, int? selectedIndex, MaterialSet? previous)
    {
        ReleaseClip();
        ClearAssetView();
        SetLiveVisible(false);
        SetNotice(false, animate: false);
        IFocusEditor active = item.IsDocument
            ? new DocumentEditor(this, item, previous)
            : new FocusEditor(this, item, selectedIndex, previous);
        editor = active;
        Scroll.Offset = default;
        PageHost.Content = active.Root;
        SelectionTray.Content = active.Tray;
        SelectionTray.IsVisible = true;
        Reveal(active.Root, 10, horizontal: true);
        active.Start();
    }

    private interface IFocusEditor : IDisposable
    {
        Control Root { get; }
        Control Tray { get; }
        void Start();
    }

    private static Button Glyph(string label, string icon, Action click)
    {
        var b = Button(label, click, "flat");
        SetGlyph(b, icon, label);
        b.Width = b.Height = 40;
        return b;
    }

    private sealed partial class FocusEditor : IFocusEditor
    {
        private readonly MainWindow host;
        private readonly MaterialSet item;
        private MaterialSet? previous;
        private readonly int? selectedIndex;
        private readonly CutList model = new();
        private readonly FocusTimeline timeline;
        public Control Root { get; }
        public Control Tray { get; }
        private readonly TextBlock position = Text("", 16, Ink, true), length = Text("", 13, Muted),
            selectionTime = Text("", 13, Teal, true), status = Text("", 12, Muted);
        private readonly Image frame = new() { Stretch = Stretch.Uniform };
        private readonly Border monitor;
        private readonly Grid upper;
        private readonly StackPanel right;
        private readonly TextBlock slate = Text("", 14, Muted);
        private readonly StackPanel ranges = Stack(3), captions = Stack(4);
        private readonly Button play, listen, loop, previousFrame, nextFrame, add, remove, export, put;
        private readonly Button zoomOut, zoomIn, fitAll, fitSelection;
        private readonly Slider scale = new() { Classes = { "timelineScale" }, Minimum = 0, Maximum = 1, Width = 112, Height = 40,
            SmallChange = .25, LargeChange = 1 };
        private readonly TextBlock span = Text("", 12, Muted);
        private bool adjustingScale;
        private readonly ComboBox format = new() { MinWidth = 130, MaxWidth = 194, HorizontalAlignment = HorizontalAlignment.Left };
        private readonly NumericUpDown start = Seconds(T("开始（秒）")), end = Seconds(T("结束（秒）"));
        private readonly string[] formats;
        private readonly TextBox search = new() { PlaceholderText = T("搜索字幕，定位原句") };
        private readonly ComboBox tracks = new() { HorizontalAlignment = HorizontalAlignment.Stretch, MaxDropDownHeight = 194 };
        private readonly List<(string Name, JsonNode? Asset)> sidecars = [];
        private readonly List<(TimeCut Cut, string Text)> cues = [];
        private readonly Action<bool> switchTab;
        private bool updating, switched, saving, loopEnabled, closed;
        private int cueTicket;
        private string Target => formats[Math.Max(0, format.SelectedIndex)];
        private bool Active => !closed && !host.closing && host.editor == this;

        private static NumericUpDown Seconds(string label)
        {
            var field = new NumericUpDown { Minimum = 0, Maximum = 86400, Increment = .01m,
                FormatString = "0.000", HorizontalAlignment = HorizontalAlignment.Stretch, MinWidth = 105 };
            AutomationProperties.SetName(field, label);
            return field;
        }

        public FocusEditor(MainWindow host, MaterialSet item, int? selectedIndex, MaterialSet? previous)
        {
            this.host = host;
            this.item = item;
            this.previous = previous;
            this.selectedIndex = selectedIndex;
            model.Restore(item.Cuts);
            timeline = new FocusTimeline(model, Changed);
            timeline.ViewChanged += Reframe;
            formats = item.IsTranscript ? ["subtitles"] : item.IsAudio ? ["audio", "subtitles"]
                : ["video", "audio", "frame", "gif", "subtitles"];
            format.ItemsSource = formats.Select(ExportName).ToArray();
            format.SelectedIndex = Math.Max(0, Array.IndexOf(formats, item.Format));
            AutomationProperties.SetName(format, T("导出格式"));
            export = Button(T("保存片段"), () => host.Do(Save), "primary");
            export.MinHeight = 42;
            put = Button(previous == null ? T("加入素材篮") : T("更新素材篮"), Store, "task");
            ToolTip.SetTip(put, previous == null ? T("加入素材篮") : T("更新素材篮"));
            var tray = Columns("Auto,*,Auto,Auto", format, selectionTime, put, export);
            tray.ColumnSpacing = 10;
            tray.SizeChanged += (_, e) =>
            {
                bool compact = e.NewSize.Width < (Language == DefaultLanguage ? 565 : 720);
                selectionTime.IsVisible = !compact;
                put.Content = compact ? Icon("tray") : previous == null ? T("加入素材篮") : T("更新素材篮");
                format.MinWidth = compact ? 110 : 140;
                format.MaxWidth = compact ? 130 : 194;
                export.Padding = compact ? new Thickness(10, 6) : new Thickness(20, 8);
            };
            Tray = Card(tray, 9);

            var back = Glyph(T("关闭裁剪"), "back", () =>
            {
                if (item.LiveTask != null) host.Navigate(0);
                else host.ShowBasket(previous != null);
            });
            var name = Text(item.Title, 14, Muted);
            name.TextTrimming = TextTrimming.CharacterEllipsis;
            name.MaxLines = 1;
            ToolTip.SetTip(name, item.Title);
            var retry = Glyph(T("重新载入"), "refresh", () => host.Do(() => item.IsTranscript ? LoadCaptions() : LoadView(true)));
            var heading = Columns("Auto,Auto,*,Auto", back, Heading("In Focus", 27), name, retry);
            heading.ColumnSpacing = 14;
            var playLabel = T("播放选区");
            play = Glyph(playLabel, "play", TogglePlayback);
            play.Classes.Remove("glyph");
            play.Padding = default;
            play.Classes.Remove("flat");
            play.Classes.Add("primary");
            play.CornerRadius = new CornerRadius(20);
            loop = Glyph(T("循环预览"), "loop", () => { loopEnabled = !loopEnabled; SelectChoice(loop!, loopEnabled); });
            loop.Classes.Add("choice");
            loop.Classes.Remove("flat");
            loop.Classes.Remove("glyph");
            loop.Padding = default;
            loop.CornerRadius = new CornerRadius(18);
            listen = Glyph(T("试听"), "audio", ToggleListen);
            previousFrame = Glyph(T("上一帧"), "stepBack", () => Step(-1));
            nextFrame = Glyph(T("下一帧"), "stepNext", () => Step(1));
            var transport = Row(1, previousFrame, play, nextFrame, loop, listen);
            transport.IsVisible = !item.IsTranscript;
            var counter = Row(7, position, length);
            var controls = AdaptivePair(counter, transport, 435);
            controls.RowSpacing = 2;
            zoomOut = Glyph(T("缩小时间轴"), "min", () => Zoom(model.Scale - 1));
            zoomIn = Glyph(T("放大时间轴"), "add", () => Zoom(model.Scale + 1));
            fitSelection = Glyph(T("适应选区"), "fitCut", () => { if (model.FitCut()) Reframe(); });
            fitAll = Glyph(T("适应全片"), "fitAll", () => Zoom(0));
            AutomationProperties.SetName(scale, T("时间轴缩放"));
            scale.ValueChanged += (_, _) => { if (!adjustingScale) Zoom(scale.Value); };
            span.TextAlignment = TextAlignment.Right;
            span.MinWidth = 59;
            span.Margin = new Thickness(0, 0, 5, 0);
            var zoom = Row(1, span, zoomOut, scale, zoomIn, fitSelection, fitAll);
            var strip = AdaptivePair(controls, zoom, 815);
            strip.SizeChanged += (_, e) =>
            {
                zoom.HorizontalAlignment = e.NewSize.Width >= 815 ? HorizontalAlignment.Right : HorizontalAlignment.Center;
                scale.Width = Math.Clamp(e.NewSize.Width - 262, 68, 112);
            };
            slate.TextAlignment = TextAlignment.Center;
            slate.Margin = new Thickness(18);
            slate.TextWrapping = TextWrapping.Wrap;
            slate.TextTrimming = TextTrimming.CharacterEllipsis;
            slate.MaxLines = 5;
            if (item.IsTranscript) { slate.FontSize = 21; slate.Foreground = Ink; }
            AutomationProperties.SetName(frame, T("片段预览"));
            monitor = new Border
            {
                CornerRadius = new CornerRadius(13), ClipToBounds = true,
                Background = Palette.Brush("#EAF1ED"), BoxShadow = BoxShadows.Parse("inset 0 2 6 0 #18223937"),
                Child = new Grid { Children = { frame, slate } }, Height = 244
            };

            var startHere = Button(T("设为起点"), () => Mark(false), "flat");
            var endHere = Button(T("设为终点"), () => Mark(true), "flat");
            var points = Columns("*,*", Stack(4, Text(T("开始（秒）"), 12, Muted), start, startHere),
                Stack(4, Text(T("结束（秒）"), 12, Muted), end, endHere));
            add = Glyph(T("添加片段"), "add", () => { model.Append(); Changed(true); });
            remove = Glyph(T("移除片段"), "min", () => { model.Remove(); Changed(true); });
            var newCut = Columns("*,Auto,Auto", Text(T("所选片段"), 14, Ink, true), remove, add);
            newCut.ColumnSpacing = 0;
            var rangeList = new ScrollViewer { Content = ranges, MaxHeight = 118, HorizontalScrollBarVisibility = Avalonia.Controls.Primitives.ScrollBarVisibility.Disabled };
            var cutView = Stack(5, points, Divider(), newCut, rangeList);

            AutomationProperties.SetName(search, T("搜索字幕"));
            AutomationProperties.SetName(tracks, T("字幕轨道"));
            var open = Glyph(T("导入字幕"), "folder", () => host.Do(ImportCaptions));
            search.TextChanged += (_, _) => RenderCaptions();
            var captionView = Stack(7, Columns("*,Auto", tracks, open), search, new ScrollViewer { Content = captions, MaxHeight = 145 });
            var cutTab = Button(T("片段"), () => { }, "choice");
            var captionTab = Button(T("字幕"), () => { }, "choice");
            var tabs = SegmentStrip(Row(2, cutTab, captionTab));
            void Switch(bool showCaptions)
            {
                switched = showCaptions;
                SelectChoice(cutTab, !switched);
                SelectChoice(captionTab, switched);
                cutView.IsVisible = !switched;
                captionView.IsVisible = switched;
                if (switched && sidecars.Count == 0) SetTracks();
                if (switched && tracks.SelectedIndex >= 0 && cues.Count == 0) host.Do(LoadCaptions);
                host.Reveal(switched ? captionView : cutView, 5);
            }
            switchTab = Switch;
            Switch(false);
            cutTab.Click += (_, _) => Switch(false);
            captionTab.Click += (_, _) => Switch(true);
            tracks.SelectionChanged += (_, _) => { if (!updating && switched) host.Do(LoadCaptions); };
            format.SelectionChanged += (_, _) =>
            {
                if (Target == "subtitles") Switch(true);
                Sync();
            };
            right = Stack(10, tabs, cutView, captionView);
            upper = AdaptivePair(monitor, right, 750);
            upper.ColumnSpacing = 22;
            upper.SizeChanged += Fit;
            status.MaxLines = 2;
            status.TextTrimming = TextTrimming.CharacterEllipsis;
            AutomationProperties.SetLiveSetting(status, AutomationLiveSetting.Polite);
            var body = Stack(6, upper, strip, timeline);
            status.IsVisible = false;
            var content = Stack(10, heading, status, Card(body, 16));
            if (!item.IsTranscript && !host.Capability("processing"))
                content.Children.Add(Card(host.MediaInstallPanel("processing"), 14));
            Root = content;
            start.ValueChanged += (_, _) => Numeric(false);
            end.ValueChanged += (_, _) => Numeric(true);
            Sync();
            RebuildRanges();
            SetTransport();
        }

        private void Fit(object? sender, SizeChangedEventArgs e)
        {
            var width = upper.Bounds.Width;
            if (width < 1) return;
            bool wide = width >= 750;
            right.Width = wide ? Math.Clamp(width * .32, 300, 345) : double.NaN;
            monitor.Height = wide ? Math.Clamp(host.ClientSize.Height - 476, 210, 395) :
                Math.Clamp(width * .47, 148, 282);
        }

        public void Start()
        {
            host.SizeChanged += Fit;
            if (item.IsTranscript)
            {
                switchTab(true);
                return;
            }
            host.InstallChanged += Installed;
            if (host.Capability("processing")) host.Do(() => LoadView(true));
            else
            {
                slate.Text = T("启用「转码与剪辑」即可预览时间轴。");
                Status(T("可以先设置时间，稍后再导出。"));
            }
            if (Target == "subtitles") SetTracks();
        }
        private void Installed()
        {
            if (Active && !host.installerBusy && host.Capability("processing") && !ready)
                host.Do(() => LoadView(true));
        }
        private void Status(string message)
        {
            status.IsVisible = !string.IsNullOrEmpty(message);
            status.Text = message;
            ToolTip.SetTip(status, message);
        }
        private void Zoom(double level)
        {
            if (!timeline.Dragging && model.Zoom(level)) Reframe();
        }

        private void Reframe()
        {
            if (!Active) return;
            StopPlayback();
            SyncScale();
            timeline.InvalidateVisual();
            if (!item.IsTranscript && ready)
                host.Do(() => LoadView(false, rescale: true));
        }

        private void SyncScale()
        {
            adjustingScale = true;
            try
            {
                timeline.CanZoom = ready;
                scale.Maximum = Math.Max(.000001, model.MaxScale);
                scale.Value = model.Scale;
                scale.IsEnabled = ready && model.MaxScale > 0;
                zoomIn.IsEnabled = scale.IsEnabled && model.Scale < model.MaxScale - .000001;
                zoomOut.IsEnabled = fitAll.IsEnabled = scale.IsEnabled && model.Scale > .000001;
                fitSelection.IsEnabled = scale.IsEnabled;
                var time = TimeCut.Stamp(model.View.Length, model.View.Length < 10);
                span.Text = T("{0:0.##}×", model.Duration / model.View.Length);
                var hint = T("可见时长 {0} · 缩放 {1:0.##}×", time, model.Duration / model.View.Length);
                if (!item.IsTranscript && model.View.Length > CutList.PreviewSpan + .000001)
                    hint += "   ·   " + T("仅载入光标附近 30 秒的预览");
                ToolTip.SetTip(scale, hint);
                ToolTip.SetTip(span, hint);
                AutomationProperties.SetHelpText(scale, hint);
            }
            finally { adjustingScale = false; }
        }
        private void Step(int direction)
        {
            model.Seek(model.Head + direction * model.Step, true);
            model.Follow(model.Head);
            Changed(true);
        }
        private void Mark(bool right)
        {
            model.Mark(right, model.Head);
            Changed(true);
        }
        private void Numeric(bool right)
        {
            if (updating || (right ? end : start).Value is not decimal value) return;
            model.Mark(right, (double)value);
            Changed(true);
        }
        private void Changed(bool commit)
        {
            StopPlayback();
            Sync();
            if (item.IsTranscript)
            {
                if (commit) RebuildRanges();
                return;
            }
            if (!commit)
            {
                Scrub();
                return;
            }
            RebuildRanges();
            if (Active && host.Capability("processing"))
                host.Do(() => LoadView(false));
        }
        private void Sync()
        {
            updating = true;
            try
            {
                start.Maximum = end.Maximum = (decimal)model.Duration;
                start.Increment = end.Increment = (decimal)model.Step;
                start.Value = (decimal)model.Current.Start;
                end.Value = (decimal)model.Current.End;
                add.IsEnabled = model.Items.Count < CutList.Limit;
                remove.IsEnabled = model.Items.Count > 1;
                selectionTime.Text = Target == "frame" ? T("每段首帧 · {0} 张", model.Items.Count)
                    : T("{0} 段 · {1:0.###} 秒", model.Items.Count, model.Items.Sum(r => r.Length));
                SyncScale();
                UpdateClock();
            }
            finally { updating = false; }
        }
        private void UpdateClock()
        {
            if (item.IsTranscript && cues.Count > 0)
            {
                int lo = 0, hi = cues.Count;
                while (lo < hi)
                {
                    int middle = (lo + hi) / 2;
                    if (cues[middle].Cut.Start <= model.Head) lo = middle + 1;
                    else hi = middle;
                }
                var line = cues[Math.Max(0, lo - 1)];
                slate.Text = model.Head >= line.Cut.Start && model.Head <= line.Cut.End ? line.Text : "·";
            }
            position.Text = TimeCut.Stamp(model.Head, true);
            length.Text = ready ? "/ " + TimeCut.Stamp(model.Duration) + (model.Fps > 0 ? $"    ·    {model.Fps:0.###} fps" : "") : "";
            timeline.InvalidateVisual();
        }
        private void RebuildRanges()
        {
            ranges.Children.Clear();
            for (int i = 0; i < model.Items.Count; i++)
            {
                int index = i;
                var cut = model.Items[i];
                var b = Button(cut.ToString(), () => { model.Select(index); Changed(true); }, "choice");
                b.Content = Row(10, Text($"{i + 1:00}", 11, Teal, true), Text(cut.ToString(), 13, Ink, true));
                b.HorizontalContentAlignment = HorizontalAlignment.Left;
                b.HorizontalAlignment = HorizontalAlignment.Stretch;
                b.MinHeight = 36;
                SelectChoice(b, i == model.Index);
                ranges.Children.Add(b);
            }
            if (ranges.Children.Count > 2)
            {
                var selected = ranges.Children[model.Index];
                Dispatcher.UIThread.Post(() => { if (Active && selected.Parent == ranges) selected.BringIntoView(); });
            }
        }

        private bool Prepare()
        {
            if (saving) return false;
            if (model.Items.Distinct().Count() != model.Items.Count)
            {
                Status(T("存在相同的片段，请调整起止点或移除重复项。"));
                return false;
            }
            if (Target == "gif" && model.Items.Any(c => c.Length > 60))
            {
                Status(T("GIF 片段最长为 60 秒"));
                return false;
            }
            if (Target == "subtitles" && item.Subtitle == null && !hasCaptions)
            {
                Status(T("请选择字幕轨道或导入文字字幕。"));
                return false;
            }
            item.Format = Target;
            item.Cuts = model.Items.ToArray();
            return true;
        }

        private void Finish(bool toBasket)
        {
            if (!Active) return;
            if (selectedIndex is int index)
            {
                host.chosen.Remove(index);
                host.visualFormats.Remove(index);
            }
            if (!toBasket && item.LiveTask != null) host.Navigate(0);
            else host.ShowBasket(toBasket || previous != null);
        }

        private void Store()
        {
            if (!Prepare()) return;
            var saved = item.Copy();
            saved.LiveTask = null;
            if (!host.StoreMaterial(saved, previous)) { Status(T("素材已在篮中，或素材篮已满。")); return; }
            Finish(true);
        }

        private async Task Save()
        {
            if (!Prepare()) return;
            if (!host.Capability("processing") && !(Target == "subtitles" && item.Subtitle != null))
            {
                host.Alert(T("请先在「设置 → 组件与连接」启用转码与剪辑组件。"));
                return;
            }
            StopPlayback();
            saving = true;
            export.IsEnabled = put.IsEnabled = false;
            int count = item.Cuts.Length;
            try
            {
                await host.QueueMaterial(item);
                if (previous != null) host.basket.Remove(previous);
                if (!Active) return;
                Finish(false);
                host.Alert(T("已加入 {0} 个片段。", count), false, true);
            }
            catch (Exception error)
            {
                if (previous != null && item.Cuts.Length < count)
                {
                    var remaining = item.Copy();
                    if (host.StoreMaterial(remaining, previous)) previous = remaining;
                }
                if (!Active) return;
                model.Restore(item.Cuts);
                Sync();
                RebuildRanges();
                Status(EngineMessage(error.Message));
            }
            finally
            {
                saving = false;
                export.IsEnabled = put.IsEnabled = true;
            }
        }
    }
}
