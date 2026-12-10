using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Controls.Shapes;
using ShapePath = Avalonia.Controls.Shapes.Path;

namespace Ufd.Desktop;

internal static class Design
{
    public static readonly IBrush Ink = Brush.Parse("#193539"), Muted = Brush.Parse("#536E71"),
        Edge = Brush.Parse("#D9E4DF"), Teal = Brush.Parse("#256B64");
    public static TextBlock Text(string value, double size = 14, IBrush? color = null, bool strong = false) => new()
    {
        Text = value,
        FontSize = size,
        Foreground = color ?? Ink,
        FontWeight = strong ? FontWeight.SemiBold : FontWeight.Normal,
        VerticalAlignment = VerticalAlignment.Center,
        TextWrapping = TextWrapping.Wrap
    };
    public static StackPanel Stack(double gap = 10, params Control[] items)
    {
        var panel = new StackPanel { Spacing = gap };
        foreach (var item in items)
            panel.Children.Add(item);
        return panel;
    }
    public static StackPanel Row(double gap, params Control[] items)
    {
        var row = Stack(gap, items);
        row.Orientation = Orientation.Horizontal;
        row.VerticalAlignment = VerticalAlignment.Center;
        return row;
    }
    public static Grid Columns(string widths, params Control[] items)
    {
        var grid = new Grid { ColumnDefinitions = new ColumnDefinitions(widths), ColumnSpacing = 12 };
        for (var i = 0; i < items.Length; i++)
        {
            Grid.SetColumn(items[i], i);
            grid.Children.Add(items[i]);
        }
        return grid;
    }
    // Use the content width, so scaling, scroll bars and translations are all accounted for.
    public static Grid AdaptivePair(Control first, Control second, double breakpoint)
    {
        var grid = Columns("*,Auto", first, second);
        grid.RowDefinitions = new RowDefinitions("Auto,Auto");
        bool? stacked = null;
        grid.SizeChanged += (_, e) =>
        {
            bool narrow = e.NewSize.Width < breakpoint;
            if (narrow == stacked)
                return;
            stacked = narrow;
            Grid.SetColumn(second, narrow ? 0 : 1);
            Grid.SetRow(second, narrow ? 1 : 0);
            grid.RowSpacing = narrow ? 6 : 0;
            grid.ColumnSpacing = narrow ? 0 : 12;
        };
        return grid;
    }
    public static Border Card(Control child, double padding = 20)
    {
        var b = new Border { Child = child, Padding = new Thickness(padding) };
        b.Classes.Add("card");
        return b;
    }
    public static Button Button(string label, Action click, string? style = null)
    {
        var b = new Button { Content = label, Classes = { "action" } };
        AutomationProperties.SetName(b, label);
        if (style != null)
            b.Classes.Add(style);
        b.Click += (_, _) => click();
        return b;
    }
    public static void SelectChoice(Button button, bool selected)
    {
        button.Classes.Set("selected", selected);
        AutomationProperties.SetItemStatus(button, selected ? T("已选中") : T("未选中"));
    }
    public static Control MenuLabel(string label)
    {
        return Row(7, Text(label, 14, Muted), Icon("chevron", Muted, 13));
    }
    public static WrapPanel Actions(params Control[] items)
    {
        var panel = new WrapPanel();
        foreach (var item in items)
        {
            item.Margin = new Thickness(0, 3, 8, 3);
            panel.Children.Add(item);
        }
        return panel;
    }
    public static Control Icon(string name, IBrush? ink = null, double size = 18)
    {
        string path = name switch
        {
            "download" => "M12 3V15 M7 10L12 15L17 10 M4 16V20H20V16",
            "assets" => "M3 7L12 2L21 7L12 12Z M3 12L12 17L21 12 M3 17L12 22L21 17",
            "batch" => "M4 5H20V19H4Z M4 9H20 M8 13H11 M8 16H15",
            "settings" => "M3 6H9 M14 6H21 M3 12H14 M19 12H21 M3 18H6 M11 18H21 M9 4V8H14V4Z M14 10V14H19V10Z M6 16V20H11V16Z",
            "link" => "M9 15L15 9 M8 13L6 15A3 3 0 0 0 10 19L13 16 M16 11L18 9A3 3 0 0 0 14 5L11 8",
            "folder" => "M3 7V5H10L13 8H21V19H3Z",
            "torrent" => "M6 3H14L19 8V21H6Z M14 3V8H19 M10 13L8 16H12L11 19L16 14H12L14 11",
            "arrow" => "M4 12H19 M13 6L19 12L13 18",
            "up" => "M6 18L18 6 M7 6H18V17",
            "tray" => "M4 13L8 5H16L20 13V19H4Z M4 13H9L11 15H13L15 13H20",
            "pulse" => "M2 13H7L10 6L14 18L17 11H22",
            "check" => "M4 12L10 18L21 6",
            "chevron" => "M6 9L12 15L18 9",
            "alert" => "M12 3L22 20H2Z M12 9V13 M12 15.5V16.5",
            "min" => "M5 12H19",
            "max" => "M5 5H19V19H5Z",
            "restore" => "M8 5H20V17 M4 9H16V21H4Z",
            "close" => "M6 6L18 18 M18 6L6 18",
            _ => "M3 8H21 M3 12H21 M3 16H21"
        };
        // Fixed view box keeps differently shaped glyphs at the same optical scale.
        var canvas = new Canvas { Width = 24, Height = 24 };
        canvas.Children.Add(new ShapePath
        {
            Data = Geometry.Parse(path),
            Stroke = ink ?? Teal,
            StrokeThickness = 1.65,
            StrokeLineCap = PenLineCap.Round,
            StrokeJoin = PenLineJoin.Round
        });
        return new Viewbox { Width = size, Height = size, Child = canvas, IsHitTestVisible = false };
    }
    public static Border IconWell(string icon, string fill = "#E7F1EA", double size = 36) => new()
    {
        Width = size,
        Height = size,
        CornerRadius = new CornerRadius(size * .32),
        Background = Brush.Parse(fill),
        Child = Icon(icon, Teal, size * .55)
    };
    public static string Bytes(double bytes)
    {
        string[] units = ["B", "KiB", "MiB", "GiB", "TiB"];
        var i = 0;
        while (bytes >= 1024 && i < units.Length - 1)
        {
            bytes /= 1024;
            i++;
        }
        return T("{0:0.#} {1}", bytes, units[i]);
    }
}

// A few open cubic paths give the header its texture. They are cached until the
// bounds change; no animation clock or texture allocation runs while it is idle.
internal sealed class FlowLines : Control
{
    private readonly List<(StreamGeometry Curve, Pen Pen)> paths = [];
    private StreamGeometry ribbon = new();
    private static readonly LinearGradientBrush Glaze = new()
    {
        StartPoint = new RelativePoint(0, .6, RelativeUnit.Relative),
        EndPoint = new RelativePoint(1, .25, RelativeUnit.Relative),
        GradientStops = [new GradientStop(Color.Parse("#008CC4B9"), 0),
            new GradientStop(Color.Parse("#597BB9AD"), .40), new GradientStop(Color.Parse("#72A4CDD9"), .73),
            new GradientStop(Color.Parse("#269DBEDD"), 1)]
    };
    private Size size;
    private readonly ScaleTransform scale = new(1, 1);
    private int motion;
    public FlowLines()
    {
        IsHitTestVisible = false;
        ClipToBounds = true;
        RenderTransform = scale;
        OpacityMask = new LinearGradientBrush
        {
            StartPoint = new RelativePoint(0, 0, RelativeUnit.Relative),
            EndPoint = new RelativePoint(1, 0, RelativeUnit.Relative),
            GradientStops = [new GradientStop(Colors.Transparent, 0), new GradientStop(Colors.Black, .18),
                new GradientStop(Colors.Black, .82), new GradientStop(Colors.Transparent, 1)]
        };
    }
    public void Emphasize(bool focus, bool reduced)
    {
        int ticket = ++motion;
        var from = scale.ScaleY;
        var target = focus ? 1.16 : 1.0;
        if (reduced || TopLevel.GetTopLevel(this) is not { } window)
        {
            scale.ScaleY = 1;
            return;
        }
        var timer = System.Diagnostics.Stopwatch.StartNew();
        void Step(TimeSpan timestamp)
        {
            if (ticket != motion || !IsEffectivelyVisible)
                return;
            double t = Math.Min(1, timer.Elapsed.TotalSeconds / .34);
            scale.ScaleY = from + (target - from) * (1 - Math.Pow(1 - t, 3));
            if (t < 1)
                window.RequestAnimationFrame(Step);
        }
        Step(default);
    }
    public override void Render(DrawingContext ctx)
    {
        base.Render(ctx);
        var w = Bounds.Width;
        var h = Bounds.Height;
        if (w < 1 || h < 1)
            return;
        if (size != Bounds.Size)
        {
            paths.Clear();
            size = Bounds.Size;
            ribbon = new StreamGeometry();
            using (var c = ribbon.Open())
            {
                c.BeginFigure(new Point(-w * .1, h * .71), true);
                c.CubicBezierTo(new Point(w * .26, h * 1.02), new Point(w * .32, -h * .34), new Point(w * .64, h * .26));
                c.CubicBezierTo(new Point(w * .81, h * .53), new Point(w * .94, -h * .14), new Point(w * 1.08, h * .04));
                c.LineTo(new Point(w * 1.08, h * .46));
                c.CubicBezierTo(new Point(w * .94, h * .31), new Point(w * .81, h * 1.12), new Point(w * .64, h * .60));
                c.CubicBezierTo(new Point(w * .44, h * .23), new Point(w * .39, h * .70), new Point(-w * .1, h * .98));
                c.EndFigure(true);
            }
            for (int i = 0; i < 22; i++)
            {
                var t = i / 21.0;
                var g = new StreamGeometry();
                using (var c = g.Open())
                {
                    c.BeginFigure(new Point(-w * .1, h * (.71 + t * .27)), false);
                    c.CubicBezierTo(new Point(w * (.26 + t * .13), h * (1.02 - t * .32)),
                        new Point(w * (.32 + t * .12), h * (-.34 + t * .57)), new Point(w * .64, h * (.26 + t * .34)));
                    c.CubicBezierTo(new Point(w * .81, h * (.53 + t * .59)), new Point(w * .94, h * (-.14 + t * .45)),
                        new Point(w * 1.08, h * (.04 + t * .42)));
                    c.EndFigure(false);
                }
                var brush = new LinearGradientBrush
                {
                    StartPoint = new RelativePoint(0, 0, RelativeUnit.Relative),
                    EndPoint = new RelativePoint(1, .2, RelativeUnit.Relative),
                    GradientStops = [
                    new GradientStop(Color.Parse("#0089B9AE"),0), new GradientStop(Color.Parse("#9985ADA3"),.4),
                    new GradientStop(Color.Parse("#AD91B8BE"),.72), new GradientStop(Color.Parse("#287AAEA8"),1)]
                };
                paths.Add((g, new Pen(brush, i % 6 == 0 ? 1.35 : .9)));
            }
        }
        ctx.DrawGeometry(Glaze, null, ribbon);
        foreach (var (curve, pen) in paths)
            ctx.DrawGeometry(null, pen, curve);
    }
}

