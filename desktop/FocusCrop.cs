using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Media;
using Avalonia.Media.Imaging;
using static Ufd.Desktop.Design;

namespace Ufd.Desktop;

// All authoring coordinates are original pixels. The preview may have a
// smaller pixel grid, so neither DPI nor zoom participates in the saved crop.
internal sealed class FocusCrop : Control
{
    [Flags]
    private enum Drag { None = 0, Left = 1, Top = 2, Right = 4, Bottom = 8, Draw = 16, Move = 32, Pan = 64 }
    private static readonly IBrush Bed = Palette.Brush("#EDF3F0"), Dim = Brush.Parse("#8A112B2D");
    private static readonly Pen Paper = new(Brushes.White, 1.2), Rim = new(Teal, 2.5),
        Handle = new(Brushes.White, 3.4, lineCap: PenLineCap.Round),
        Shadow = new(Brush.Parse("#A01B4540"), 5.6, lineCap: PenLineCap.Round),
        Thirds = new(Brush.Parse("#91FFFFFF"), 1);
    private static readonly Cursor Cross = new(StandardCursorType.Cross), Move = new(StandardCursorType.SizeAll),
        Horizontal = new(StandardCursorType.SizeWestEast), Vertical = new(StandardCursorType.SizeNorthSouth),
        Diagonal = new(StandardCursorType.TopLeftCorner), Reverse = new(StandardCursorType.TopRightCorner);

    private Bitmap? image;
    private PixelRect whole, before;
    private Drag mode;
    private IPointer? held;
    private Point start, pan, origin;
    private Rect initial;
    private double zoom = 1;
    internal double Zoom => zoom;
    internal int SourceWidth => whole.Width;
    internal int SourceHeight => whole.Height;
    internal PixelRect Region { get; private set; }
    internal event Action? Changed;
    internal bool Dragging => held != null;

    internal FocusCrop()
    {
        Focusable = ClipToBounds = true;
        Height = 372;
        Cursor = Cross;
        AutomationProperties.SetName(this, T("图片选区"));
        AutomationProperties.SetHelpText(this, T("拖动框选，方向键微调。滚轮缩放，中键平移。"));
        SizeChanged += (_, _) => InvalidateVisual();
    }

    internal void SetImage(Bitmap? bitmap, int width = 0, int height = 0, PixelRect? restore = null)
    {
        Release();
        image?.Dispose();
        image = bitmap;
        whole = new(0, 0, width, height);
        zoom = 1;
        pan = default;
        Region = restore is { Width: > 0, Height: > 0 } r && r.X >= 0 && r.Y >= 0 &&
            r.X <= width - r.Width && r.Y <= height - r.Height ? r : whole;
        Refresh();
    }

    private void Refresh()
    {
        InvalidateVisual();
        Changed?.Invoke();
    }

    internal Rect ImageArea
    {
        get
        {
            if (image == null) return default;
            var scale = zoom * Math.Min(Math.Max(1, Bounds.Width - 28) / whole.Width,
                Math.Max(1, Bounds.Height - 28) / whole.Height);
            double w = whole.Width * scale, h = whole.Height * scale;
            double dx = Math.Max(0, (w - Bounds.Width) / 2 + 14), dy = Math.Max(0, (h - Bounds.Height) / 2 + 14);
            return new((Bounds.Width - w) / 2 + Math.Clamp(pan.X, -dx, dx),
                (Bounds.Height - h) / 2 + Math.Clamp(pan.Y, -dy, dy), w, h);
        }
    }

    private Rect SelectionArea
    {
        get
        {
            var area = ImageArea;
            var s = area.Width / whole.Width;
            return new(area.X + s * Region.X, area.Y + s * Region.Y, s * Region.Width, s * Region.Height);
        }
    }

    internal void SetZoom(double value, Point? pointer = null)
    {
        if (image == null || held != null || !double.IsFinite(value)) return;
        var old = ImageArea;
        double next = Math.Clamp(value, 1, 8);
        if (Math.Abs(next - zoom) < .0001) return;
        var center = new Rect(Bounds.Size).Center;
        var pivot = pointer ?? center;
        double k = next / zoom;
        pan = new(pivot.X + (old.Center.X - pivot.X) * k - center.X,
            pivot.Y + (old.Center.Y - pivot.Y) * k - center.Y);
        zoom = next;
        Refresh();
    }

    internal void Preset(int w, int h)
    {
        if (image == null || held != null) return;
        int units = w > 0 && h > 0 ? Math.Min(whole.Width / w, whole.Height / h) : 0;
        Region = units > 0 ? new((whole.Width - units*w)/2, (whole.Height - units*h)/2, units*w, units*h) : whole;
        zoom = 1;
        pan = default;
        Refresh();
    }

    public override void Render(DrawingContext c)
    {
        var bounds = new Rect(Bounds.Size);
        c.DrawRectangle(Bed, null, bounds, 12, 12);
        if (image == null) return;
        using var clip = c.PushClip(new RoundedRect(bounds, 12));
        var area = ImageArea;
        var r = SelectionArea;
        c.DrawRectangle(Brushes.White, null, area);
        c.DrawImage(image, area);
        if (Region != whole)
        {
            void Shade(double x, double y, double w, double h)
            {
                if (w > 0 && h > 0) c.DrawRectangle(Dim, null, new Rect(x, y, w, h));
            }
            Shade(area.X, area.Y, area.Width, r.Y - area.Y);
            Shade(area.X, r.Bottom, area.Width, area.Bottom - r.Bottom);
            Shade(area.X, r.Y, r.X - area.X, r.Height);
            Shade(r.Right, r.Y, area.Right - r.Right, r.Height);
            if (held != null && mode != Drag.Pan && r.Width > 52 && r.Height > 52)
                for (int i = 1; i <= 2; ++i)
                {
                    var x = r.X + r.Width * i / 3;
                    var y = r.Y + r.Height * i / 3;
                    c.DrawLine(Thirds, new(x, r.Top), new(x, r.Bottom));
                    c.DrawLine(Thirds, new(r.Left, y), new(r.Right, y));
                }
        }
        c.DrawRectangle(null, Rim, r);
        c.DrawRectangle(null, Paper, r);
        void Corner(double x, double y, int sx, int sy)
        {
            double length = Math.Min(14, Math.Min(r.Width, r.Height) * .32);
            if (length < 2) return;
            void Draw(Pen p)
            {
                c.DrawLine(p, new(x, y), new(x + sx * length, y));
                c.DrawLine(p, new(x, y), new(x, y + sy * length));
            }
            Draw(Shadow);
            Draw(Handle);
        }
        Corner(r.Left, r.Top, 1, 1);
        Corner(r.Right, r.Top, -1, 1);
        Corner(r.Left, r.Bottom, 1, -1);
        Corner(r.Right, r.Bottom, -1, -1);
    }

    private Drag Hit(Point p)
    {
        if (image == null) return Drag.None;
        var r = SelectionArea;
        if (r.Inflate(11).Contains(p))
        {
            var x = p.X < r.Center.X ? Drag.Left : Drag.Right;
            var y = p.Y < r.Center.Y ? Drag.Top : Drag.Bottom;
            var dx = Math.Min(Math.Abs(p.X - r.Left), Math.Abs(p.X - r.Right));
            var dy = Math.Min(Math.Abs(p.Y - r.Top), Math.Abs(p.Y - r.Bottom));
            var edge = (dx <= 10 ? x : Drag.None) | (dy <= 10 ? y : Drag.None);
            if (edge != Drag.None) return edge;
            if (r.Contains(p) && Region != whole) return Drag.Move;
        }
        return ImageArea.Contains(p) ? Drag.Draw : Drag.None;
    }

    private void PointAt(Drag hit) => Cursor = hit switch
    {
        Drag.None => Cursor.Default,
        Drag.Move or Drag.Pan => Move,
        Drag.Left or Drag.Right => Horizontal,
        Drag.Top or Drag.Bottom => Vertical,
        Drag.Draw => Cross,
        _ => hit == (Drag.Left | Drag.Top) || hit == (Drag.Right | Drag.Bottom) ? Diagonal : Reverse
    };

    protected override void OnPointerWheelChanged(PointerWheelEventArgs e)
    {
        base.OnPointerWheelChanged(e);
        if (image == null || e.Handled || held != null || e.Delta.Y == 0) return;
        var pos = e.GetPosition(this);
        SetZoom(zoom * Math.Pow(1.22, e.Delta.Y), pos);
        PointAt(Hit(pos));
        e.Handled = true;
    }

    protected override void OnPointerPressed(PointerPressedEventArgs e)
    {
        base.OnPointerPressed(e);
        if (image == null || held != null) return;
        var buttons = e.GetCurrentPoint(this).Properties;
        start = e.GetPosition(this);
        mode = buttons.IsMiddleButtonPressed ? Drag.Pan : buttons.IsLeftButtonPressed ? Hit(start) : Drag.None;
        if (mode == Drag.None) return;
        Focus();
        initial = ImageArea;
        origin = new(initial.Center.X - Bounds.Width / 2, initial.Center.Y - Bounds.Height / 2);
        before = Region;
        held = e.Pointer;
        held.Capture(this);
        PointAt(mode);
        InvalidateVisual();
        e.Handled = true;
    }

    private PixelRect Shift(PixelRect region, int dx, int dy) =>
        new(Math.Clamp(region.X + dx, 0, whole.Width - region.Width),
            Math.Clamp(region.Y + dy, 0, whole.Height - region.Height), region.Width, region.Height);

    private void Update(Point p)
    {
        var delta = p - start;
        double scale = whole.Width / initial.Width;
        int dx = (int)Math.Round(delta.X * scale), dy = (int)Math.Round(delta.Y * scale);
        if (mode == Drag.Pan) pan = new(origin.X + delta.X, origin.Y + delta.Y);
        else if (mode == Drag.Move) Region = Shift(before, dx, dy);
        else if (mode == Drag.Draw)
        {
            int x = (int)Math.Round((start.X - initial.X) * scale);
            int y = (int)Math.Round((start.Y - initial.Y) * scale);
            int x2 = Math.Clamp((int)Math.Round((p.X - initial.X) * scale), 0, whole.Width);
            int y2 = Math.Clamp((int)Math.Round((p.Y - initial.Y) * scale), 0, whole.Height);
            if (x == x2 || y == y2 || Math.Abs(delta.X) + Math.Abs(delta.Y) < 3) return;
            Region = new(Math.Min(x, x2), Math.Min(y, y2), Math.Abs(x - x2), Math.Abs(y - y2));
        }
        else
        {
            int l = before.X, t = before.Y, r = before.Right, b = before.Bottom;
            if ((mode & Drag.Left) != 0) l = Math.Clamp(l + dx, 0, r - 1);
            if ((mode & Drag.Right) != 0) r = Math.Clamp(r + dx, l + 1, whole.Width);
            if ((mode & Drag.Top) != 0) t = Math.Clamp(t + dy, 0, b - 1);
            if ((mode & Drag.Bottom) != 0) b = Math.Clamp(b + dy, t + 1, whole.Height);
            Region = new(l, t, r - l, b - t);
        }
        Refresh();
    }

    protected override void OnPointerMoved(PointerEventArgs e)
    {
        base.OnPointerMoved(e);
        var pos = e.GetPosition(this);
        if (held == null) PointAt(Hit(pos));
        else if (e.Pointer == held) { Update(pos); e.Handled = true; }
    }

    private void Release()
    {
        var pointer = held;
        held = null;
        mode = Drag.None;
        pointer?.Capture(null);
        InvalidateVisual();
    }

    protected override void OnPointerReleased(PointerReleasedEventArgs e)
    {
        base.OnPointerReleased(e);
        if (e.Pointer != held) return;
        var pos = e.GetPosition(this);
        Update(pos);
        Release();
        PointAt(Hit(pos));
        e.Handled = true;
    }

    protected override void OnPointerCaptureLost(PointerCaptureLostEventArgs e)
    {
        base.OnPointerCaptureLost(e);
        if (held == e.Pointer) Release();
    }

    protected override void OnKeyDown(KeyEventArgs e)
    {
        base.OnKeyDown(e);
        if (image == null) return;
        if (e.Key == Key.Escape && held != null)
        {
            Region = before;
            pan = origin;
            Release();
        }
        else if (held != null) return;
        else if (e.Key == Key.A && e.KeyModifiers.HasFlag(KeyModifiers.Control)) Preset(0, 0);
        else if (e.Key is Key.Add or Key.OemPlus) SetZoom(zoom * 1.4);
        else if (e.Key is Key.Subtract or Key.OemMinus) SetZoom(zoom / 1.4);
        else if (e.Key == Key.D0) SetZoom(1);
        else
        {
            int d = e.KeyModifiers.HasFlag(KeyModifiers.Shift) ? 10 : 1;
            int dx = e.Key == Key.Left ? -d : e.Key == Key.Right ? d : 0;
            int dy = e.Key == Key.Up ? -d : e.Key == Key.Down ? d : 0;
            if (dx == 0 && dy == 0) return;
            Region = Shift(Region, dx, dy);
        }
        Refresh();
        e.Handled = true;
    }
}
