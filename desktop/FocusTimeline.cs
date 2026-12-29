using System.Globalization;
using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Media;
using Avalonia.Media.Imaging;
using static Ufd.Desktop.Design;

namespace Ufd.Desktop;

internal readonly record struct TimeCut(double Start, double End)
{
    public double Length => End - Start;
    public static string Stamp(double t, bool precise = false)
    {
        var value = TimeSpan.FromMilliseconds(Math.Round(t * 1000));
        var hours = (int)value.TotalHours;
        return (hours > 0 ? $"{hours}:" : "") + $"{value.Minutes:00}:{value.Seconds:00}" +
            (precise ? $".{value.Milliseconds:000}" : "");
    }
    public override string ToString() => $"{Stamp(Start, true)} – {Stamp(End, true)}";
}

// All input methods use the same half-open intervals in original media time.
internal sealed class CutList
{
    public const int Limit = 32;
    public const double PreviewSpan = 30;
    private readonly List<TimeCut> items = [new(0, 15)];
    public IReadOnlyList<TimeCut> Items => items;
    public int Index { get; private set; }
    public double Duration { get; private set; } = 86400;
    public double Fps { get; private set; }
    public double Step => Fps > 0 ? 1 / Fps : .01;
    public TimeCut View { get; private set; } = new(0, PreviewSpan);
    private double MinimumSpan => Math.Min(Duration, Math.Clamp(4 * Step, .125, PreviewSpan));
    public double MaxScale => Math.Log2(Duration / MinimumSpan);
    public double Scale => Math.Clamp(Math.Log2(Duration / View.Length), 0, MaxScale);
    public TimeCut Current => items[Index];
    public double Head { get; private set; }

    public void SetMedia(double duration, double fps)
    {
        if (!double.IsFinite(duration) || duration < .001)
            throw new InvalidDataException(T("预览时间无效"));
        Duration = Math.Min(86400, duration);
        Fps = fps is >= .1 and <= 480 ? fps : 0;
        for (int i = 0; i < items.Count; ++i)
            items[i] = Normalize(items[i]);
        Head = Math.Clamp(Head, 0, Duration);
        Window(View.Start, View.Length);
    }

    private bool Window(double from, double span)
    {
        if (!double.IsFinite(from) || !double.IsFinite(span)) return false;
        span = Math.Clamp(span, MinimumSpan, Duration);
        from = Math.Clamp(from, 0, Duration - span);
        var next = new TimeCut(from, Math.Min(from + span, Duration));
        if (next == View) return false;
        View = next;
        return true;
    }

    public bool SetView(double from) => Window(from, View.Length);

    // One scale step doubles the pixels per second. Changing the viewport
    // never edits a cut or moves the playhead.
    public bool Zoom(double scale, double? pivot = null)
    {
        if (!double.IsFinite(scale)) return false;
        double anchor = pivot ?? (Head >= View.Start && Head <= View.End
            ? (Head - View.Start) / View.Length : .5);
        double span = Duration / Math.Pow(2, Math.Clamp(scale, 0, MaxScale));
        return Window(View.Start + (View.Length - span) * Math.Clamp(anchor, 0, 1), span);
    }

    public bool FitCut()
    {
        double span = Math.Clamp(Current.Length * 1.3, MinimumSpan, Duration);
        return Window((Current.Start + Current.End - span) / 2, span);
    }

    // The overview can span the whole source. Read only one bounded strip
    // around the cursor even when the source is several hours long.
    public TimeCut Preview
    {
        get
        {
            if (View.Length <= PreviewSpan + .000001) return View;
            var cursor = Head >= View.Start && Head <= View.End ? Head : (View.Start + View.End) / 2;
            var tile = Math.Floor((cursor - View.Start + .000001) / PreviewSpan);
            var offset = Math.Min(View.Start + tile * PreviewSpan, View.End - PreviewSpan);
            return new(offset, Math.Min(offset + PreviewSpan, View.End));
        }
    }

    // Do not start a pair of decoders every four frames at maximum zoom.
    // Playback can sample a wider strip without changing the visible scale.
    public TimeCut PlaybackPreview
    {
        get
        {
            if (View.Length >= 3 || (Current.Start >= View.Start && Current.End <= View.End))
                return Preview;
            var tile = Math.Floor(Math.Max(0, Head - Current.Start + .000001) / 3);
            var offset = Math.Min(Current.Start + tile * 3, Math.Max(0, Duration - 3));
            return new(offset, Math.Min(offset + 3, Duration));
        }
    }

    public void Follow(double t)
    {
        if (t < View.Start || t > View.End)
            SetView(t - View.Length / 3);
    }

    private TimeCut Normalize(TimeCut range)
    {
        double a = Math.Clamp(range.Start, 0, Duration - .001);
        return new(a, Math.Clamp(range.End, a + .001 > Duration ? Duration : a + .001, Duration));
    }

    public void Seek(double at, bool snap = false)
    {
        Head = Math.Clamp(snap && Fps > 0 ? Math.Round(at * Fps) / Fps : at, 0, Duration);
    }

    public void Edge(bool right, double at, bool snap = false)
    {
        Seek(at, snap);
        var range = Current;
        double gap = snap && Fps > 0 ? Math.Min(Step, range.Length) : .001;
        if (right)
            range = range with { End = Math.Max(range.Start + gap, Head) };
        else
            range = range with { Start = Math.Min(range.End - gap, Head) };
        items[Index] = Normalize(range);
        Seek(right ? Current.End : Current.Start);
    }

    // After seeking outside the existing cut, I or O moves the opposite edge
    // along with it. Dragging a handle, in contrast, never swaps its role.
    public void Mark(bool right, double at)
    {
        // At the ends of the file, keep at least one frame in a newly marked
        // video cut. A one-millisecond sliver may contain no frame at all.
        var gap = Math.Min(Duration, Fps > 0 ? Step : .001);
        Seek(right ? Math.Max(gap, at) : Math.Min(Duration - gap, at));
        if (right && Head <= Current.Start || !right && Head >= Current.End)
        {
            double length = Current.Length;
            var next = right ? new TimeCut(Head - length, Head) : new TimeCut(Head, Head + length);
            items[Index] = Normalize(next);
        }
        Edge(right, Head);
        Follow(Head);
    }

    public void Replace(TimeCut range, bool follow = true)
    {
        items[Index] = Normalize(range);
        Seek(Current.Start);
        if (follow) Follow(Head);
    }

    public void Select(int index)
    {
        Index = Math.Clamp(index, 0, items.Count - 1);
        Seek(Current.Start);
        Follow(Head);
    }

    public void Append()
    {
        if (items.Count == Limit) return;
        double start = Head < Current.Start || Head >= Current.End ? Head : Current.End;
        if (start >= Duration - .001) start = 0;
        items.Add(Normalize(new(start, start + Math.Min(15, Math.Max(1, Duration / 4)))));
        Select(items.Count - 1);
    }

    public void Remove()
    {
        if (items.Count == 1) return;
        items.RemoveAt(Index);
        Select(Index);
    }
    public void Restore(IEnumerable<TimeCut> cuts)
    {
        var input = cuts.Take(Limit).Select(Normalize).ToArray();
        if (input.Length == 0) return;
        items.Clear();
        items.AddRange(input);
        Select(0);
    }
}

internal sealed class FocusTimeline : Control
{
    private enum Mode { None, In, Out, Seek, Overview, Slide, Pan }
    private readonly CutList model;
    private readonly Action<bool> changed;
    private static readonly IBrush Porcelain = Palette.Brush("#E8F2EE"), Glass = Brush.Parse("#9FDCE3DE"),
        Grip = Brush.Parse("#206D63"), Active = Brush.Parse("#144C4B"), Wave = Brush.Parse("#388D86"),
        Distant = Brush.Parse("#92B8CD"), Shade = Brush.Parse("#85152D31"), Light = Brush.Parse("#E8FFF6");
    private static readonly IPen Guide = new Pen(Brush.Parse("#BAD1CC")), Hairline = new Pen(Brushes.White, 1.5),
        Pin = new Pen(Active, 1.5), Outline = new Pen(Grip, 2), CursorEdge = new Pen(Brush.Parse("#4A10292A"), 3.5);
    private static readonly Cursor Resize = new(StandardCursorType.SizeWestEast), Pick = new(StandardCursorType.Hand);
    private const double Left = 12, Top = 23, Bottom = 107;
    private double WidthInView => Math.Max(1, Bounds.Width - 2 * Left);
    private double X(double t) => Left + WidthInView * (t - model.View.Start) / model.View.Length;
    private double TimeAt(double x) => model.View.Start + Fraction(x) * model.View.Length;
    private double Fraction(double x) => Math.Clamp((x - Left) / WidthInView, 0, 1);
    private IPointer? capture;
    private Mode mode, hover;
    private Point? over;
    private TimeCut before, previousView;
    private double anchor, previousHead, startX;
    internal TimeCut? Sample { get; set; }
    internal TimeCut View => model.View;
    internal bool CanZoom { get; set; }
    internal event Action? ViewChanged;
    internal IReadOnlyList<Bitmap> Film { get; set; } = [];
    internal byte[] Peaks { get; set; } = [];
    internal TimeCut[] Lines { get; set; } = [];
    internal bool Dragging => capture != null;

    // Retain at most three previously visited 30-second strips. Only decoded,
    // small previews live here. The engine still validates every new input.
    private readonly record struct Strip(TimeCut Range, IReadOnlyList<Bitmap> Images, byte[] Peaks);
    private readonly List<Strip> recent = new(3);

    internal void ClearSamples(bool remember, bool reset)
    {
        if (reset)
        {
            foreach (var strip in recent)
                foreach (var image in strip.Images) image.Dispose();
            recent.Clear();
        }
        if (!reset && remember && Sample is { Length: >= 29.99 } range &&
            (Film.Count > 0 || Peaks.Length > 0))
        {
            int prior = recent.FindIndex(s => Math.Abs(s.Range.Start - range.Start) < 1);
            if (prior >= 0 || recent.Count == 3)
            {
                int remove = Math.Max(0, prior);
                foreach (var image in recent[remove].Images) image.Dispose();
                recent.RemoveAt(remove);
            }
            recent.Add(new(range, Film, Peaks));
        }
        else foreach (var image in Film) image.Dispose();
        Film = [];
        Peaks = [];
        Sample = null;
        InvalidateVisual();
    }

    internal Bitmap? FrameNear(double time)
    {
        static Bitmap? Find(double t, TimeCut range, IReadOnlyList<Bitmap> images)
        {
            if (images.Count == 0 || t < range.Start || t > range.End || range.Length <= 0) return null;
            return images[Math.Clamp((int)((t - range.Start) / range.Length * images.Count), 0, images.Count - 1)];
        }
        if (Sample is { } current && Find(time, current, Film) is { } frame) return frame;
        for (int i = recent.Count - 1; i >= 0; --i)
            if (Find(time, recent[i].Range, recent[i].Images) is { } image) return image;
        return null;
    }

    public FocusTimeline(CutList model, Action<bool> changed)
    {
        this.model = model;
        this.changed = changed;
        Height = 137;
        Focusable = true;
        Cursor = Pick;
        AutomationProperties.SetName(this, T("片段时间轴"));
        var guide = T("滚轮缩放，Shift + 滚轮平移。拖动两端选取，方向键微调，I 和 O 标记起止点。");
        AutomationProperties.SetHelpText(this, guide);
        ToolTip.SetTip(this, guide);
    }

    public override void Render(DrawingContext c)
    {
        var rail = new Rect(Left, Top, WidthInView, Bottom - Top);
        c.DrawRectangle(Brushes.Transparent, null, new Rect(Bounds.Size));
        double a = X(model.Current.Start), b = X(model.Current.End);
        // Align marks to real time, including when zoomed into the middle of a long file.
        double needed = Math.Max(.001, model.View.Length / Math.Clamp(Math.Floor(WidthInView / 98), 2, 12));
        double unit = Math.Pow(10, Math.Floor(Math.Log10(needed)));
        double interval = unit * (needed <= unit ? 1 : needed <= 2 * unit ? 2 : needed <= 5 * unit ? 5 : 10);
        var first = Math.Ceiling((model.View.Start - .0000001) / interval);
        for (int i = 0; i <= 13; ++i)
        {
            var t = (first + i) * interval;
            if (t > model.View.End + .0000001) break;
            var x = X(t);
            var label = new FormattedText(TimeCut.Stamp(t, interval < 1), CultureInfo.InvariantCulture,
                FlowDirection.LeftToRight, Typeface.Default, 11, Muted);
            c.DrawText(label, new(Math.Clamp(x - label.Width / 2, 0, Math.Max(0, Bounds.Width - label.Width)), 0));
            for (int j = i == 0 ? -4 : 0; j < 5; ++j)
            {
                var px = X(t + j * interval / 5);
                if (px < Left || px > rail.Right) continue;
                c.DrawLine(Guide, new(px, j == 0 ? 15 : 19), new(px, 22));
            }
        }
        c.DrawRectangle(Porcelain, null, rail, 8, 8);
        using (c.PushClip(new RoundedRect(rail, 8)))
        {
            // Project each real strip at its own time. Empty parts of a long
            // source are seekable, without implying they have been downloaded.
            bool overview = model.View.Length > CutList.PreviewSpan + .000001 && Lines.Length == 0;
            if (overview)
            {
                for (int i = 0; i <= 13; ++i)
                {
                    var x = X((first + i) * interval);
                    if (x > rail.Right) break;
                    c.DrawLine(Guide, new(x, Top), new(x, Bottom));
                }
                foreach (var strip in recent)
                    PaintStrip(c, rail, strip.Range, strip.Images, strip.Peaks, a, b);
            }
            if (Sample is { } current)
                PaintStrip(c, rail, current, Film, Peaks, a, b);
            if (Film.Count == 0 && Peaks.Length == 0)
                c.DrawLine(Guide, rail.Center.WithX(Left), rail.Center.WithX(rail.Right));
            double last = -1;
            foreach (var line in Lines)
            {
                if (line.Start >= model.View.End) break;
                if (line.End <= model.View.Start) continue;
                var left = Math.Max(Left, X(line.Start));
                var right = Math.Min(rail.Right, X(line.End));
                if (right < last + .5) continue;
                last = right;
                c.DrawRectangle(line.End > model.Current.Start && line.Start < model.Current.End ? Wave : Distant,
                    null, new Rect(left, Top + 24, Math.Max(1, right - left - 2), 36), 5, 5);
            }
            var dim = Film.Count > 0 || overview && recent.Any(s => s.Images.Count > 0) ? Shade : Glass;
            if (a > Left) c.DrawRectangle(dim, null, new Rect(Left, Top, Math.Min(WidthInView, a - Left), rail.Height));
            if (b < rail.Right) c.DrawRectangle(dim, null, new Rect(Math.Max(Left, b), Top, Math.Min(WidthInView, rail.Right - b), rail.Height));
            if (overview && Sample.HasValue) DrawSeekHint(c, rail);
            if (over is { } pos && capture == null && hover == Mode.Seek)
                c.DrawLine(Hairline, pos.WithY(Top), pos.WithY(Bottom));
        }
        if (b >= Left && a <= rail.Right)
        {
            var selected = new Rect(Math.Max(a, Left), Top, Math.Max(0, Math.Min(b, rail.Right) - Math.Max(a, Left)), rail.Height);
            c.DrawRectangle(null, Outline, selected, 6, 6);
        }
        void Handle(double x, Mode edge)
        {
            if (x < Left - .01 || x > rail.Right + .01) return;
            bool active = mode == edge || hover == edge;
            double width = active ? 18 : 15;
            x += edge == Mode.In ? -3 : 3;
            c.DrawRectangle(active ? Active : Grip, null, new Rect(x - width / 2, Top - 1, width, rail.Height + 2), 7, 7);
            c.DrawRectangle(Light, null, new Rect(x - 1.5, rail.Center.Y - 10, 3, 20), 1.5, 1.5);
        }
        Handle(a, Mode.In);
        Handle(b, Mode.Out);
        double head = X(model.Head);
        if (head >= Left && head <= rail.Right)
        {
            c.DrawLine(CursorEdge, new(head, Top), new(head, Bottom));
            c.DrawLine(Hairline, new(head, Top), new(head, Bottom));
            c.DrawEllipse(Brushes.White, Pin, new(head, Top - 3), 4.5, 4.5);
        }
        // The lower overview always spans the entire source.
        double Full(double seconds) => Left + seconds / model.Duration * WidthInView;
        c.DrawRectangle(Porcelain, null, new Rect(Left, 120, WidthInView, 7), 3.5, 3.5);
        for (int i = 0; i < model.Items.Count; i++)
        {
            var cut = model.Items[i];
            c.DrawRectangle(i == model.Index ? Grip : Distant, null,
                new Rect(Full(cut.Start), 120, Math.Max(2, Full(cut.End) - Full(cut.Start)), 7), 3.5, 3.5);
        }
        if (model.Duration > model.View.Length)
        {
            var width = Math.Max(5, Full(model.View.End) - Full(model.View.Start));
            c.DrawRectangle(null, Pin, new Rect(Math.Min(rail.Right - width, Full(model.View.Start)), 117, width, 13), 5, 5);
        }
        c.DrawLine(Pin, new(Full(model.Head), 115), new(Full(model.Head), 132));
    }

    private void PaintStrip(DrawingContext c, Rect rail, TimeCut sampled, IReadOnlyList<Bitmap> images,
        byte[] peaks, double a, double b)
    {
        var leftEdge = X(sampled.Start);
        var stripWidth = X(sampled.End) - leftEdge;
        var visibleLeft = Math.Max(leftEdge, Left);
        var visibleRight = Math.Min(leftEdge + stripWidth, rail.Right);
        if (visibleRight <= visibleLeft) return;
        c.FillRectangle(Porcelain, new Rect(visibleLeft, Top, visibleRight - visibleLeft, rail.Height));
        var filmHeight = peaks.Length == 0 ? rail.Height : 55;
        for (int i = 0; i < images.Count; ++i)
        {
            var cell = new Rect(leftEdge + stripWidth * i / images.Count, Top, stripWidth / images.Count + .5, filmHeight);
            if (cell.Right < Left || cell.Left > rail.Right) continue;
            if (cell.Width > WidthInView) cell = cell.Intersect(rail);
            var img = images[i];
            var scale = Math.Min(2, Math.Max(cell.Width / img.Size.Width, cell.Height / img.Size.Height));
            var size = img.Size * scale;
            using (c.PushClip(cell))
                c.DrawImage(img, new Rect(cell.Center.X - size.Width / 2, cell.Center.Y - size.Height / 2, size.Width, size.Height));
        }
        if (peaks.Length > 0 && visibleRight > visibleLeft)
        {
            double top = images.Count > 0 ? Top + filmHeight : Top, y = (top + Bottom) / 2;
            var bars = Math.Clamp((int)((visibleRight - visibleLeft) / 3), 1, peaks.Length);
            double step = (visibleRight - visibleLeft) / bars;
            var max = Math.Max(16, (int)peaks.Max());
            for (int i = 0; i < bars; ++i)
            {
                var x = visibleLeft + i * step;
                int index = Math.Clamp((int)((x - leftEdge) / stripWidth * peaks.Length), 0, peaks.Length - 1);
                double v = Math.Sqrt((double)peaks[index] / max);
                double h = Math.Max(1, v * (Bottom - top - 6));
                c.DrawRectangle(x >= a && x <= b ? Wave : Distant, null,
                    new Rect(x, y - h / 2, Math.Max(1, step - 1.4), h), 1.2, 1.2);
            }
        }
    }

    private void DrawSeekHint(DrawingContext c, Rect rail)
    {
        if (Sample is not { } current) return;
        double start = model.View.Start, gap = 0, mid = 0;
        foreach (var part in recent.Select(s => s.Range).Append(current).OrderBy(t => t.Start))
        {
            if (part.End <= start || part.Start >= model.View.End) continue;
            if (part.Start - start > gap) { gap = part.Start - start; mid = start + gap / 2; }
            start = Math.Max(start, part.End);
        }
        if (model.View.End - start > gap) { gap = model.View.End - start; mid = start + gap / 2; }
        var label = new FormattedText(T("点击此处预览"), CultureInfo.InvariantCulture, FlowDirection.LeftToRight,
            Typeface.Default, 12, Active);
        if (gap / model.View.Length * rail.Width < label.Width + 32) return;
        var rect = new Rect(X(mid) - label.Width / 2 - 9, rail.Center.Y - label.Height / 2 - 5, label.Width + 18, label.Height + 10);
        c.DrawRectangle(Porcelain, null, rect, 12, 12);
        c.DrawText(label, new(rect.Left + 9, rect.Top + 5));
    }

    private Mode Hit(Point pos)
    {
        if (pos.Y > Bottom + 5) return Mode.Overview;
        var l = X(model.Current.Start);
        var r = X(model.Current.End);
        if (pos.Y >= Top - 4)
        {
            double dl = l < Left - 1 ? double.PositiveInfinity : Math.Abs(pos.X - l + 3);
            double dr = r > Left + WidthInView + 1 ? double.PositiveInfinity : Math.Abs(pos.X - r - 3);
            if (Math.Min(dl, dr) < 14) return dl < dr ? Mode.In : Mode.Out;
            if (pos.Y > Bottom - 21 && pos.X > l && pos.X < r) return Mode.Slide;
        }
        return Mode.Seek;
    }

    private void Reframe(bool changedView)
    {
        if (!changedView) return;
        if (over is { } pos)
        {
            hover = Hit(pos);
            Cursor = hover is Mode.In or Mode.Out ? Resize : Pick;
        }
        ViewChanged?.Invoke();
        InvalidateVisual();
    }

    protected override void OnPointerWheelChanged(PointerWheelEventArgs e)
    {
        base.OnPointerWheelChanged(e);
        if (!CanZoom || capture != null || e.Handled) return;
        double delta = Math.Abs(e.Delta.X) > Math.Abs(e.Delta.Y) ? e.Delta.X : e.Delta.Y;
        if (delta == 0) return;
        bool horizontal = Math.Abs(e.Delta.X) > Math.Abs(e.Delta.Y) || e.KeyModifiers.HasFlag(KeyModifiers.Shift);
        Reframe(horizontal
            ? model.SetView(model.View.Start - delta * .16 * model.View.Length)
            : model.Zoom(model.Scale + delta * .5, Fraction(e.GetPosition(this).X)));
        e.Handled = true;
    }

    protected override void OnPointerPressed(PointerPressedEventArgs e)
    {
        base.OnPointerPressed(e);
        var buttons = e.GetCurrentPoint(this).Properties;
        if (capture != null || !(buttons.IsLeftButtonPressed || CanZoom && buttons.IsMiddleButtonPressed)) return;
        Focus();
        var pos = e.GetPosition(this);
        before = model.Current;
        previousView = model.View;
        previousHead = model.Head;
        startX = pos.X;
        anchor = TimeAt(pos.X);
        mode = buttons.IsMiddleButtonPressed ? Mode.Pan : Hit(pos);
        capture = e.Pointer;
        capture.Capture(this);
        if (mode is Mode.Seek or Mode.Overview) Update(pos);
        InvalidateVisual();
        e.Handled = true;
    }

    private void Update(Point pos)
    {
        var t = TimeAt(pos.X);
        switch (mode)
        {
            case Mode.In: case Mode.Out:
                double edge = mode == Mode.In ? before.Start : before.End;
                model.Edge(mode == Mode.Out, edge + t - anchor, true);
                break;
            case Mode.Seek: model.Seek(t, true); break;
            case Mode.Overview:
                model.Seek(Fraction(pos.X) * model.Duration, true);
                model.SetView(model.Head - model.View.Length / 2);
                break;
            case Mode.Slide:
                var start = Math.Clamp(before.Start + t - anchor, 0, Math.Max(0, model.Duration - before.Length));
                model.Replace(new(start, start + before.Length), false);
                model.Seek(anchor + start - before.Start);
                break;
            case Mode.Pan:
                model.SetView(previousView.Start + (startX - pos.X) / WidthInView * previousView.Length);
                break;
        }
        changed(false);
        InvalidateVisual();
    }

    protected override void OnPointerMoved(PointerEventArgs e)
    {
        base.OnPointerMoved(e);
        var pos = e.GetPosition(this);
        if (capture == e.Pointer)
        {
            Update(pos);
            e.Handled = true;
        }
        else if (capture == null)
        {
            over = pos;
            hover = Hit(pos);
            Cursor = hover is Mode.In or Mode.Out ? Resize : Pick;
            InvalidateVisual();
        }
    }

    protected override void OnPointerReleased(PointerReleasedEventArgs e)
    {
        base.OnPointerReleased(e);
        if (capture != e.Pointer) return;
        Update(e.GetPosition(this));
        Finish();
        e.Handled = true;
    }
    protected override void OnPointerCaptureLost(PointerCaptureLostEventArgs e)
    {
        base.OnPointerCaptureLost(e);
        if (capture == e.Pointer) Finish();
    }
    private void Finish()
    {
        var held = capture;
        capture = null;
        bool panned = mode == Mode.Pan;
        mode = hover = Mode.None;
        held?.Capture(null);
        if (panned) ViewChanged?.Invoke();
        else changed(true);
        InvalidateVisual();
    }
    protected override void OnPointerExited(PointerEventArgs e)
    {
        base.OnPointerExited(e);
        hover = Mode.None;
        over = null;
        InvalidateVisual();
    }
    protected override void OnKeyDown(KeyEventArgs e)
    {
        base.OnKeyDown(e);
        if (e.Key == Key.Escape && capture != null)
        {
            model.Replace(before, false);
            model.Seek(previousHead);
            model.SetView(previousView.Start);
            Finish();
            e.Handled = true;
            return;
        }
        if (capture != null) return;
        if (CanZoom && e.Key is Key.Add or Key.OemPlus or Key.Subtract or Key.OemMinus or Key.D0 or Key.NumPad0)
        {
            double scale = e.Key is Key.D0 or Key.NumPad0 ? 0 :
                model.Scale + (e.Key is Key.Add or Key.OemPlus ? 1 : -1);
            Reframe(model.Zoom(scale));
            e.Handled = true;
            return;
        }
        if (e.Key is Key.Left or Key.Right)
            model.Seek(model.Head + (e.Key == Key.Left ? -1 : 1) * model.Step, true);
        else if (e.Key is Key.I or Key.O)
            model.Mark(e.Key == Key.O, model.Head);
        else if (e.Key is Key.Home or Key.End)
            model.Seek(e.Key == Key.Home ? model.Current.Start : model.Current.End);
        else return;
        model.Follow(model.Head);
        changed(true);
        InvalidateVisual();
        e.Handled = true;
    }
}
