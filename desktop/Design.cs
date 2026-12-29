using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Controls.Shapes;

namespace Ufd.Desktop;

internal static class Design
{
    public static readonly IBrush Ink = Palette.Brush("#203739"), Muted = Palette.Brush("#58706F"),
        Edge = Palette.Brush("#DBE7E2"), Teal = Palette.Brush("#206D63"), Mist = Palette.Brush("#E5F2ED");
    internal static LinearGradientBrush Glaze(string upper, string middle, string lower) => new()
    {
        StartPoint = new RelativePoint(.5, 0, RelativeUnit.Relative),
        EndPoint = new RelativePoint(.5, 1, RelativeUnit.Relative),
        GradientStops = [new GradientStop(Color.Parse(upper), 0),
            new GradientStop(Color.Parse(middle), .5), new GradientStop(Color.Parse(lower), 1)]
    };
    public static TextBlock Text(string value, double size = 14, IBrush? color = null, bool strong = false) => new()
    {
        Text = value,
        FontSize = size,
        Foreground = color ?? Ink,
        FontWeight = strong ? FontWeight.SemiBold : FontWeight.Normal,
        VerticalAlignment = VerticalAlignment.Center,
        TextWrapping = TextWrapping.Wrap
    };
    private static readonly FontFamily ChineseBookFace = new("Songti SC, SimSun, Noto Serif CJK SC, Noto Serif SC, serif");
    private static readonly FontFamily LatinBookFace = new("Baskerville Old Face, Baskerville, Georgia, Liberation Serif, serif");
    public static TextBlock Heading(string title, double size)
    {
        var heading = Text(title, size);
        bool chinese = Language is DefaultLanguage or "zh-TW" or "ja";
        heading.FontFamily = chinese ? ChineseBookFace : LatinBookFace;
        heading.FontWeight = chinese ? FontWeight.SemiBold : FontWeight.Normal;
        heading.LetterSpacing = chinese ? 1.1 : .15;
        return heading;
    }
    public static Control PageHeading(string title, TextBlock hint, Control? status = null, string? shortHint = null)
    {
        var titleLine = Heading(title, 34);
        Control headingText = titleLine;
        if (status != null)
            headingText = Columns("Auto,*", headingText, status);
        var subtitle = hint.Text;
        var lines = Stack(4, headingText, hint);
        lines.VerticalAlignment = VerticalAlignment.Center;
        var flow = new PorcelainFlow { Height = 70, IsHitTestVisible = false };
        var heading = Columns("*,Auto", lines, flow);
        heading.SizeChanged += (_, e) =>
        {
            double available = e.NewSize.Width;
            titleLine.FontSize = available < 550 ? 28 : available < 850 ? 31 : 34;
            if (shortHint != null)
                hint.Text = available < 540 ? shortHint : subtitle;
            double width = Math.Min(available * .55, available - (Language == DefaultLanguage ? 355 : 530));
            flow.IsVisible = width >= 200;
            flow.Width = Math.Max(0, width);
        };
        return heading;
    }
    public static Border Divider() => new() { Height = 1, Background = Edge, IsHitTestVisible = false };
    public static Control SectionTitle(string label, string glyph)
    {
        var title = Columns("Auto,*", Icon(glyph, Teal, 21), Text(label, 17, Ink, true));
        title.ColumnSpacing = 9;
        title.VerticalAlignment = VerticalAlignment.Center;
        return title;
    }
    public static Border SegmentStrip(Control items) => new()
    {
        Classes = { "segments" }, Child = items,
        HorizontalAlignment = HorizontalAlignment.Left, VerticalAlignment = VerticalAlignment.Center
    };
    public static void SetGlyph(Button button, string icon, string name)
    {
        button.Content = Icon(icon, Teal, 19);
        button.Classes.Set("glyph", true);
        ToolTip.SetTip(button, name);
        AutomationProperties.SetName(button, name);
    }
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
    public static Grid AdaptivePair(Control first, Control second, double breakpoint, double minFirstWidth = 0)
    {
        var grid = Columns("*,Auto", first, second);
        grid.RowDefinitions = new RowDefinitions("Auto,Auto");
        bool? stacked = null;
        void Fit()
        {
            bool narrow = grid.Bounds.Width < breakpoint ||
                (minFirstWidth > 0 && grid.Bounds.Width < minFirstWidth + second.Bounds.Width + 12);
            if (narrow == stacked)
                return;
            stacked = narrow;
            grid.ColumnDefinitions = new ColumnDefinitions(narrow ? "*" : "*,Auto");
            Grid.SetColumn(second, narrow ? 0 : 1);
            Grid.SetRow(second, narrow ? 1 : 0);
            grid.RowSpacing = narrow ? 10 : 0;
            grid.ColumnSpacing = narrow ? 0 : 12;
        }
        grid.SizeChanged += (_, _) => Fit();
        if (minFirstWidth > 0)
            second.SizeChanged += (_, _) => Fit();
        return grid;
    }
    public static Control Preference(Control label, Control editor, double breakpoint = 525)
    {
        label.VerticalAlignment = VerticalAlignment.Center;
        editor.VerticalAlignment = VerticalAlignment.Center;
        var pair = AdaptivePair(label, editor, breakpoint);
        pair.SizeChanged += (_, e) => editor.HorizontalAlignment =
            e.NewSize.Width < breakpoint ? HorizontalAlignment.Left : HorizontalAlignment.Right;
        return pair;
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
        var panel = new WrapPanel { ItemSpacing = 8, LineSpacing = 8 };
        foreach (var item in items)
            panel.Children.Add(item);
        return panel;
    }
    public static Control Icon(string name, IBrush? ink = null, double size = 18)
    {
        string path = name switch
        {
            "top" => "M4 4H20 M12 20V8 M6 14L12 8L18 14",
            "search" => "M18 10.5A7.5 7.5 0 1 1 3 10.5A7.5 7.5 0 1 1 18 10.5 M16 16L21 21",
            "tiles" => "M3 3H10V10H3Z M14 3H21V10H14Z M3 14H10V21H3Z M14 14H21V21H14Z",
            "lines" => "M4 6H6 M10 6H20 M4 12H6 M10 12H20 M4 18H6 M10 18H20",
            "play" => "M7 4L20 12L7 20Z",
            "focusStill" => "M9 4H5Q3 4 3 6V10M15 4H19Q21 4 21 6V10M3 14V18Q3 20 5 20H9M21 14V18Q21 20 19 20H15M7 9H17V15H7Z",
            "previous" => "M15 5L8 12L15 19",
            "next" => "M9 5L16 12L9 19",
            "resetCrop" => "M5 3V16Q5 19 8 19H21 M3 5H16Q19 5 19 8V21 M10 14L21 3",
            "pause" => "M8 5V19M16 5V19",
            "loop" => "M3 11Q3 6 8 6H20L16 2M21 13Q21 18 16 18H4L8 22",
            "stepBack" => "M5 5V19M19 5L9 12L19 19Z",
            "stepNext" => "M19 5V19M5 5L15 12L5 19Z",
            "fitCut" => "M8 4H5V20H8 M16 4H19V20H16 M10 9V15 M14 9V15",
            "developer" => "M7 6L1.8 12L7 18 M17 6L22.2 12L17 18 M14 3L10 21",
            "cloud" => "M6 18.5H17.5C23.5 18.5 24 10 18.5 9.2C17.5 2 6 2 5.3 10C0 10.8 0.6 18.5 6 18.5Z",
            "fitAll" => "M3 5V19 M21 5V19 M6 12H18 M10 8L6 12L10 16 M14 8L18 12L14 16",
            "caption" => "M3 5H21V19H3ZM6 12H9M12 12H18M6 15H13M16 15H18",
            "add" => "M5 12H19M12 5V19",
            "focus" => "M9 4H5Q3 4 3 6V10M15 4H19Q21 4 21 6V10M3 14V18Q3 20 5 20H9M21 14V18Q21 20 19 20H15M9.5 8L16 12L9.5 16Z",
            "audio" => "M9 17V6L19 4V15 M9 15C7 14 4 15 4 17C4 20 9 20 9 17 M19 13C17 12 14 13 14 15C14 18 19 18 19 15",
            "video" => "M5 4H19Q21 4 21 6V18Q21 20 19 20H5Q3 20 3 18V6Q3 4 5 4Z M10 8.5L15.5 12L10 15.5Z",
            "image" => "M3 4H21V20H3Z M4 17L10 11L14 15L17 12L21 16",
            "file" => "M6 3H14L19 8V21H6Z M14 3V8H19",
            "download" => "M12 3V15 M6.8 9.9L12 15.1L17.2 9.9 M3 15V18Q3 21 6 21H18Q21 21 21 18V15",
            "assets" => "M2 7L12 2L22 7L12 12Z M2 12L12 17L22 12 M2 17L12 22L22 17",
            "batch" => "M8 5H21 M8 12H21 M8 19H21 M3 5H3.4 M3 12H3.4 M3 19H3.4",
            "plugins" => "M4 4H10V10H4Z M4 14H10V20H4Z M14 14H20V20H14Z M17 3V11 M13 7H21",
            "settings" => "M3 6H9 M14 6H21 M3 12H14 M19 12H21 M3 18H6 M11 18H21 M9 4V8H14V4Z M14 10V14H19V10Z M6 16V20H11V16Z",
            "link" => "M9.5 14.5L14.5 9.5 M7 10L4 13A5 5 0 0 0 11 20L14 17 M17 14L20 11A5 5 0 0 0 13 4L10 7",
            "folder" => "M2.5 7V6Q2.5 4 4.5 4H9L11.5 7H19.5Q21.5 7 21.5 9V17.5Q21.5 20 19 20H5Q2.5 20 2.5 17.5Z M3 10H21",
            "clipboard" => "M8 5H5Q3 5 3 7V19Q3 21 5 21H19Q21 21 21 19V7Q21 5 19 5H16 M9 3H15Q16 3 16 4V6Q16 7 15 7H9Q8 7 8 6V4Q8 3 9 3Z M12 10V17 M9 14L12 17L15 14",
            "globe" => "M22 12A10 10 0 1 1 2 12A10 10 0 1 1 22 12 M2 12H22 M12 2C6 7 6 17 12 22C18 17 18 7 12 2",
            "scan" => "M3 9V5Q3 3 5 3H9 M15 3H19Q21 3 21 5V9 M3 15V19Q3 21 5 21H9 M15 21H19Q21 21 21 19V15 M8 8L18 12L14 14L12 18Z",
            "preview" => "M2 12C6 3 18 3 22 12C18 21 6 21 2 12Z M15 12A3 3 0 1 1 9 12A3 3 0 1 1 15 12",
            "checklist" => "M8 6H21 M8 12H21 M8 18H21 M2 5L3.5 6.5L6 3.5 M2 11L3.5 12.5L6 9.5 M2 17L3.5 18.5L6 15.5",
            "shield" => "M12 2Q7 5 3.5 5V10C3.5 16 7 19.5 12 22C17 19.5 20.5 16 20.5 10V5Q17 5 12 2Z M8 12L11 15L16 9.5",
            "power" => "M12 2V12 M6.2 5.4A9 9 0 1 0 17.8 5.4",
            "language" => "M2 5H14 M8 2V5 M12 5Q11 13 3 17 M5 9Q6 12 10 14 M12 21L17 9L22 21 M14 17H20",
            "motion" => "M3 8H7 M2 12H6 M4 16H7 M22 12A7 7 0 1 1 8 12A7 7 0 1 1 22 12",
            "chip" => "M5 5H19V19H5Z M9 9H15V15H9Z M9 2V5 M15 2V5 M9 19V22 M15 19V22 M2 9H5 M2 15H5 M19 9H22 M19 15H22",
            "refresh" => "M21 10A9 9 0 1 0 20 16 M21 4V10H15",
            "more" => "M4 12H5 M11.5 12H12.5 M19 12H20",
            "back" => "M19 12H5 M11 6L5 12L11 18",
            "crop" => "M6 2V16Q6 18 8 18H22 M2 6H16Q18 6 18 8V22",
            "queue" => "M3 5H21 M3 12H12 M3 19H10 M18 10V21 M14 17L18 21L22 17",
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
        // Keys are restricted to the literals above, never material names or URLs.
        if (!Paths.TryGetValue(path, out var geometry)) Paths[path] = geometry = Geometry.Parse(path);
        return new Glyph(geometry, ink ?? Teal) { Width = size, Height = size, IsHitTestVisible = false };
    }

    private static readonly Dictionary<string, Geometry> Paths = [];

    internal sealed class Glyph(Geometry shape, IBrush stroke) : Control
    {
        private readonly Pen pen = new(stroke, 1.8, lineCap: PenLineCap.Round, lineJoin: PenLineJoin.Round);
        public override void Render(DrawingContext context)
        {
            double scale = Math.Min(Bounds.Width, Bounds.Height) / 24;
            if (scale <= 0) return;
            using var transform = context.PushTransform(Matrix.CreateScale(scale, scale));
            context.DrawGeometry(null, pen, shape);
        }
    }

    public static Border IconWell(string icon, string fill = "#E7F1EA", double size = 36) => new()
    {
        Width = size,
        Height = size,
        CornerRadius = new CornerRadius(size * .32),
        Background = Palette.Brush(fill),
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
