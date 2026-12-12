using System.Text.Json.Nodes;
using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Media.Imaging;
using static Ufd.Desktop.Design;

namespace Ufd.Desktop;

public partial class MainWindow
{
    private async Task ShowMediaPreview(string title, Func<decimal, Task<JsonNode?>> request, string release)
    {
        if (!Capability("processing"))
            throw new IOException(T("请先在「设置 → 组件与连接」启用转码与剪辑组件。"));

        var dialog = ToolWindow(T("视频预览"), 900, 680, resizable: true);
        var position = new NumericUpDown
        {
            Minimum = 0, Maximum = 0, Value = 0, Width = 150, Increment = .1m, FormatString = "0.###"
        };
        AutomationProperties.SetName(position, T("预览时间（秒）"));
        var status = Text("", 13, Muted);
        AutomationProperties.SetLiveSetting(status, AutomationLiveSetting.Polite);
        var frame = new Image { Stretch = Stretch.Uniform };
        var original = new Image { Stretch = Stretch.Uniform };
        AutomationProperties.SetName(frame, T("预览画面"));
        AutomationProperties.SetName(original, T("原片画面"));
        var frames = new FrameComparison(original, frame);
        void SizeImages() => frame.MaxHeight = original.MaxHeight =
            Math.Max(200, dialog.ClientSize.Height - (frames.HasOriginal ? 258 : 204));
        SizeImages();
        dialog.SizeChanged += (_, _) => SizeImages();
        var read = Button(T("查看此帧"), () => { }, "primary");
        var timeLabel = Text(T("时间（秒）"));
        var partial = false;
        var closed = false;
        Task? loading = null;
        var pending = Waiting(T("正在读取画面…"));
        pending.HorizontalAlignment = HorizontalAlignment.Center;
        var placeholder = new Border { MinHeight = 168, Child = pending, Background = Mist, CornerRadius = new CornerRadius(11) };
        static Bitmap Decode(JsonNode value)
        {
            using var stream = new MemoryStream(Convert.FromBase64String(value.GetValue<string>()));
            return new Bitmap(stream);
        }
        static void Replace(Image image, Bitmap? next)
        {
            var previous = image.Source as Bitmap;
            image.Source = next;
            previous?.Dispose();
        }
        async Task Load()
        {
            read.IsEnabled = false;
            position.IsEnabled = false;
            placeholder.IsVisible = frame.Source == null;
            status.Text = placeholder.IsVisible ? "" : T("正在读取画面…");
            try
            {
                var result = await request(position.Value ?? 0) ?? throw new IOException(T("预览没有返回画面。"));
                if (closed)
                    return;
                var duration = result["duration"]!.GetValue<decimal>();
                var current = result["frame"] ?? throw new IOException(T("预览没有返回画面。"));
                // A failed second decode must not leave two different timestamps on screen.
                var next = Decode(current);
                Bitmap? reference;
                try { reference = result["original"] is { } picture ? Decode(picture) : null; }
                catch { next.Dispose(); throw; }
                Replace(frame, next);
                Replace(original, reference);
                partial = result["partial"]?.GetValue<bool>() == true;
                timeLabel.IsVisible = position.IsVisible = read.IsVisible = !partial;
                position.Maximum = duration;
                if (result["position"] is { } actual)
                    position.Value = actual.GetValue<decimal>();
                frames.ShowOriginal(original.Source != null);
                SizeImages();
                status.Text = partial ? T("开头画面 · 已限量载入") : T("时长 {0:0.###} 秒", duration);
            }
            catch (Exception error)
            {
                if (!closed)
                    status.Text = EngineMessage(error.Message);
            }
            finally
            {
                placeholder.IsVisible = false;
                read.IsEnabled = !partial;
                position.IsEnabled = !partial;
            }
        }
        read.Click += (_, _) => loading = Load();
        dialog.Opened += (_, _) => loading = Load();
        dialog.Closed += (_, _) => closed = true;
        var fileName = Text(title, 16, Ink, true);
        fileName.MaxLines = 2;
        fileName.TextTrimming = TextTrimming.CharacterEllipsis;
        ToolTip.SetTip(fileName, title);
        var footer = Actions(Row(10, timeLabel, position), read);
        var statusPane = new ScrollViewer { Content = status, MaxHeight = 60 };
        var heading = AdaptivePair(fileName, frames.Modes, 550);
        var body = Card(Stack(12, heading, new Grid { Children = { frames, placeholder } }), 14);
        body.VerticalAlignment = VerticalAlignment.Center;
        SetToolContent(dialog, "preview", body,
            AdaptivePair(statusPane, footer, 650), T("关闭预览"));
        try { await dialog.ShowDialog(this); }
        finally
        {
            if (loading is not null)
                await loading;
            Replace(frame, null);
            Replace(original, null);
            if (!closing)
                await core.Call(release);
        }
    }
}

// Reuse the two decoded images for both views. Dragging the divider changes only
// the clip in display coordinates, never the frame, the timestamp or the decoder.
public sealed class FrameComparison : Grid
{
    private readonly Border source, result;
    private readonly TextBlock before = Text(T("原片"), 13, Muted, true);
    private readonly TextBlock after = Text(T("超分结果"), 13, Muted, true);
    private readonly Slider divider = new()
    {
        Classes = { "comparison" }, Minimum = 0, Maximum = 100, Value = 50, SmallChange = 1, LargeChange = 10
    };
    private readonly Button slide, parallel;
    private bool sideBySide, narrow;
    public bool HasOriginal { get; private set; }
    public Control Modes { get; }

    public FrameComparison(Image original, Image processed)
    {
        static Border Frame(Image image) => new()
        {
            Background = Mist, CornerRadius = new CornerRadius(11), ClipToBounds = true, Child = image
        };
        source = Frame(original);
        result = Frame(processed);
        slide = Button(T("滑动对比"), () => ChangeView(false), "choice");
        parallel = Button(T("并排对比"), () => ChangeView(true), "choice");
        Modes = SegmentStrip(Row(1, slide, parallel));
        AutomationProperties.SetName(divider, T("画面对比分界线"));
        AutomationProperties.SetHelpText(divider, T("左右拖动分界线，或按左右方向键对比原片与超分结果。"));
        RowDefinitions = new RowDefinitions("Auto,Auto,Auto,Auto");
        ColumnDefinitions = new ColumnDefinitions("*,*");
        Children.AddRange([before, after, result, source, divider]);
        SetRow(result, 1);
        SetRow(source, 1);
        SetRow(divider, 1);
        SetColumnSpan(divider, 2);
        before.Margin = new Thickness(0, 0, 0, 6);
        divider.ValueChanged += (_, _) => PositionDivider();
        source.SizeChanged += (_, _) => PositionDivider();
        SizeChanged += (_, e) =>
        {
            if (narrow == (e.NewSize.Width < 640))
                return;
            narrow = e.NewSize.Width < 640;
            if (sideBySide)
                ArrangeFrames();
        };
        ArrangeFrames();
    }

    public void ShowOriginal(bool visible)
    {
        if (HasOriginal == visible)
            return;
        HasOriginal = visible;
        ArrangeFrames();
    }

    private void ChangeView(bool side)
    {
        sideBySide = side;
        ArrangeFrames();
    }

    private void ArrangeFrames()
    {
        bool split = HasOriginal && sideBySide;
        bool stacked = split && narrow;
        bool paired = split && !narrow;
        SelectChoice(slide, !sideBySide);
        SelectChoice(parallel, sideBySide);
        Modes.IsVisible = source.IsVisible = before.IsVisible = after.IsVisible = HasOriginal;
        divider.IsVisible = HasOriginal && !sideBySide;
        ColumnSpacing = paired ? 12 : 0;
        SetColumnSpan(source, paired ? 1 : 2);
        SetColumnSpan(result, paired ? 1 : 2);
        SetColumn(result, paired ? 1 : 0);
        SetRow(result, stacked ? 3 : 1);
        SetColumn(after, stacked ? 0 : 1);
        SetRow(after, stacked ? 2 : 0);
        after.HorizontalAlignment = split ? HorizontalAlignment.Left : HorizontalAlignment.Right;
        after.Margin = new Thickness(0, stacked ? 12 : 0, 0, 6);
        PositionDivider();
    }

    private void PositionDivider()
    {
        // The compositor snapshots the clip on property assignment. Mutating only
        // RectangleGeometry.Rect leaves the previously submitted boundary on screen.
        source.Clip = divider.IsVisible
            ? new RectangleGeometry(new Rect(0, 0, source.Bounds.Width * divider.Value / 100, source.Bounds.Height))
            : null;
    }
}
