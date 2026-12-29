using System.Diagnostics;
using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Layout;
using Avalonia.Media;
using static Ufd.Desktop.Design;

namespace Ufd.Desktop;

internal sealed class NetworkDashboard : Border
{
    private static readonly IBrush Idle = Brush.Parse("#839F94");
    private static readonly FontFamily MeterFace = new("Bahnschrift, Avenir Next, Noto Sans, Noto Sans SC, sans-serif");
    private readonly TextBlock rate = Reading("0 B/s", 36);
    private readonly TextBlock peak = Reading("0 B/s", 18);
    private readonly TextBlock count = Reading(T("0 项"), 18);
    private readonly TextBlock countLabel = Text(T("下载中的任务"), 13, Muted);
    private readonly TextBlock state = Text(T("当前空闲"), 13, Muted);
    private readonly SpeedDial dial = new() { Width = 94, Height = 62 };
    private static readonly IBrush Quiet = Palette.Brush("#EDF3EF"), Receiving = Palette.Brush("#DBF2E9");
    private readonly Border activity;
    private readonly Border indicator = new() { Width = 6, Height = 6, CornerRadius = new(3) };
    private readonly NetworkTrend trend = new() { IsHitTestVisible = false };
    private readonly Grid heading, metrics, stats, chart, axis;
    private readonly TextBlock rateLabel = Text(T("当前下载速率"), 13, Muted);
    private readonly Border rule, card;
    private readonly Viewbox reading;
    private bool? inRibbon;

    public NetworkDashboard()
    {
        AutomationProperties.SetName(this, T("网络状况"));
        AutomationProperties.SetAutomationId(rate, "ufd-speed");
        AutomationProperties.SetAutomationId(peak, "ufd-network-peak");
        AutomationProperties.SetAutomationId(count, "ufd-network-downloads");
        AutomationProperties.SetAutomationId(trend, "ufd-network-trend");

        activity = new Border
        {
            Child = Row(7, indicator, state), Background = Quiet, CornerRadius = new CornerRadius(14),
            Padding = new Thickness(10, 5), VerticalAlignment = VerticalAlignment.Center
        };
        heading = Columns("*,Auto", SectionTitle(T("网络状况"), "pulse"), activity);
        rule = Divider();
        reading = new Viewbox { Child = rate, HorizontalAlignment = HorizontalAlignment.Left,
            StretchDirection = StretchDirection.DownOnly };
        var current = Columns("*,Auto", Stack(1, rateLabel, reading), dial);
        current.VerticalAlignment = VerticalAlignment.Center;
        ToolTip.SetTip(dial, T("指针表示当前速率相对最近 30 秒峰值的比例。"));
        axis = Columns("*,Auto", Text(T("30 秒前"), 11, Muted), Text(T("现在"), 11, Muted));
        chart = new Grid
        {
            RowDefinitions = new RowDefinitions("*,Auto"), Children = { trend, axis }
        };
        Grid.SetRow(axis, 1);
        var split = new Border { Background = Edge, Width = 1, Height = 31 };
        stats = Columns("*,Auto,*", Stack(3, Text(T("30 秒峰值"), 13, Muted), Fit(peak)),
            split, Stack(3, countLabel, Fit(count)));
        stats.VerticalAlignment = VerticalAlignment.Center;
        metrics = new Grid { Children = { current, chart, stats } };
        Grid.SetRow(chart, 1);
        var layout = new Grid
        {
            RowDefinitions = new RowDefinitions("Auto,Auto,*"), Children = { heading, rule, metrics }
        };
        Grid.SetRow(rule, 1);
        Grid.SetRow(metrics, 2);
        Child = card = Card(layout);
        SetRibbon(false);
    }

    private static Viewbox Fit(TextBlock metric) => new()
    {
        Child = metric, StretchDirection = StretchDirection.DownOnly,
        HorizontalAlignment = HorizontalAlignment.Left, Height = 23
    };

    // Reserve the plot before the first byte arrives. Receiving a sample must
    // never move the queue or its pause button under a stationary pointer.
    public void SetRibbon(bool ribbon, double extra = 0, bool shortWindow = false)
    {
        bool minimal = ribbon && shortWindow;
        trend.MinHeight = minimal ? 29 : ribbon ? 40 : 78 + 4 * extra;
        heading.IsVisible = rule.IsVisible = axis.IsVisible = !minimal;
        rateLabel.Text = minimal ? state.Text : T("当前下载速率");
        card.Padding = minimal ? new Thickness(16, 8, 16, 4)
            : ribbon ? new Thickness(16, 12, 16, 10) : new Thickness(20, 16, 20, 18);
        if (inRibbon == ribbon)
            return;
        inRibbon = ribbon;
        heading.MinHeight = ribbon ? 25 : 42;
        rule.Margin = ribbon ? new Thickness(0, 8) : new Thickness(0, 10, 0, 12);
        dial.IsVisible = !ribbon;
        reading.Height = ribbon ? 28 : 45;
        rate.FontSize = ribbon ? 24 : 36;
        countLabel.Text = ribbon && Language != DefaultLanguage ? T("进行中") : T("下载中的任务");
        stats.ColumnSpacing = ribbon ? 8 : 18;
        metrics.RowSpacing = ribbon ? 4 : 9;
        metrics.ColumnSpacing = ribbon ? 12 : 0;
        metrics.ColumnDefinitions = new ColumnDefinitions(ribbon ? "2*,3*" : "*");
        metrics.RowDefinitions = new RowDefinitions(ribbon ? "Auto,Auto" : "Auto,*,Auto");
        Grid.SetColumn(stats, ribbon ? 1 : 0);
        Grid.SetRow(stats, ribbon ? 0 : 2);
        Grid.SetColumnSpan(chart, ribbon ? 2 : 1);
    }

    public bool Update(double speed, int downloading, bool online, bool animate)
    {
        double maximum = trend.Sample(speed, animate);
        rate.Text = Bytes(speed) + "/s";
        rate.Foreground = speed > 0 ? Teal : Ink;
        dial.Set(maximum > 0 ? speed / maximum : 0, animate);
        peak.Text = Bytes(maximum) + "/s";
        count.Text = T("{0} 项", downloading);
        state.Text = !online ? T("核心已断开") : speed > 0 ? T("正在接收") : downloading > 0 ? T("等待数据") : T("当前空闲");
        if (!heading.IsVisible)
            rateLabel.Text = state.Text;
        indicator.Background = speed > 0 ? Teal : Idle;
        activity.Background = speed > 0 ? Receiving : Quiet;
        state.Foreground = speed > 0 ? Teal : Muted;
        return maximum > 0;
    }

    private static TextBlock Reading(string value, double size)
    {
        var label = Text(value, size, Ink, true);
        label.TextWrapping = TextWrapping.NoWrap;
        label.FontFamily = MeterFace;
        label.FontWeight = FontWeight.SemiBold;
        return label;
    }
}

internal sealed class SpeedDial : Control
{
    private static readonly Pen Tick = new(Palette.Brush("#BED4CE"), 1.55, lineCap: PenLineCap.Round);
    private static readonly Pen Lit = new(Teal, 1.75, lineCap: PenLineCap.Round);
    private static readonly Pen Hand = new(Teal, 2.2, lineCap: PenLineCap.Round);
    private static readonly Pen Ring = new(Palette.Brush("#DAEAE3"), 3, lineCap: PenLineCap.Round);
    private MeterResponse needle;
    private double target;

    public void Set(double fraction, bool animate)
    {
        fraction = Math.Clamp(fraction, 0, 1);
        if (target == fraction && (animate || needle.Value == target))
            return;
        target = fraction;
        var window = TopLevel.GetTopLevel(this) as MainWindow;
        if (!animate || window == null)
        {
            window?.Motion.Cancel(this);
            Advance(1);
            return;
        }
        window.Motion.Follow(this, .46, Advance);
    }

    private void Advance(double step)
    {
        needle.Advance(target, step);
        InvalidateVisual();
    }

    public override void Render(DrawingContext context)
    {
        Point center = new(47, 47);
        double position = needle.Value;
        Point At(double fraction, double length)
        {
            double angle = Math.PI * (1.1 * fraction - 1.05);
            return center + new Vector(Math.Cos(angle) * length, Math.Sin(angle) * length);
        }
        const int steps = 30;
        for (int i = 0; i <= steps; i++)
        {
            double x = (double)i / steps;
            context.DrawLine(x <= position ? Lit : Tick, At(x, 43), At(x, i % 5 == 0 ? 34 : 38));
        }
        context.DrawEllipse(null, Ring, center, 6, 6);
        context.DrawLine(Hand, center, At(position, 30));
        context.DrawEllipse(Teal, null, center, 3.5, 3.5);
    }
}

internal sealed class NetworkTrend : Control
{
    private const int Seconds = 30;
    private readonly double[] samples = new double[Seconds + 1];
    private long second = -1;
    private double peak, plottedCeiling = 1, shift, departing;
    private readonly double[] plotted = new double[Seconds + 1];
    private readonly double[] origins = new double[Seconds + 1];
    private static readonly IBrush Well = Palette.Brush("#F0F7F3");
    private static readonly Pen GridLine = new(Brush.Parse("#21548074"), 1);
    private static readonly Pen Zero = new(Brush.Parse("#78A9A0"), 1.45, lineCap: PenLineCap.Round);
    private static readonly Pen Trace = new(
        new LinearGradientBrush
        {
            EndPoint = new RelativePoint(1, 0, RelativeUnit.Relative),
            GradientStops = [new GradientStop(Color.Parse("#386F61"), 0),
                new GradientStop(Color.Parse("#427F75"), .62), new GradientStop(Color.Parse("#386A78"), 1)]
        }, 2.2, lineCap: PenLineCap.Round);
    private static readonly IBrush Area = new LinearGradientBrush
    {
        EndPoint = new RelativePoint(0, 1, RelativeUnit.Relative),
        GradientStops = [new GradientStop(Color.Parse("#467BB3A4"), 0),
            new GradientStop(Color.Parse("#008ACDCA"), 1)]
    };
    private static readonly IBrush Halo = Brush.Parse("#4273A99D"), Tip = Brush.Parse("#36695F");

    public double Sample(double speed, bool animate)
    {
        long now = Stopwatch.GetTimestamp() / Stopwatch.Frequency;
        int elapsed = (int)Math.Min(samples.Length, now - second);
        bool shifted = elapsed > 0 && peak > 0;
        if (elapsed > 0)
        {
            Array.Copy(samples, elapsed, samples, 0, samples.Length - elapsed);
            Array.Clear(samples, samples.Length - elapsed, elapsed);
            second = now;
        }
        bool increased = speed > samples[^1];
        if (increased)
            samples[^1] = speed;
        double previousPeak = peak;
        if (shifted || increased)
            peak = samples.Max();
        double ceiling = Math.Max(1, peak * 1.12);
        var window = TopLevel.GetTopLevel(this) as MainWindow;
        if (!animate || peak == 0 || !IsEffectivelyVisible || window == null)
        {
            bool moving = window?.Motion.IsMoving(this) == true;
            window?.Motion.Cancel(this);
            if (shifted || increased || moving || plottedCeiling != ceiling)
            {
                samples.CopyTo(plotted, 0);
                plottedCeiling = ceiling;
                shift = 0;
                InvalidateVisual();
            }
        }
        else if (shifted || increased)
        {
            // Scroll existing points horizontally. Cross-fading adjacent heights
            // would flatten a spike and draw a second one a column to its left.
            if (shifted && elapsed == 1)
            {
                departing = plotted[0];
                Array.Copy(plotted, 1, plotted, 0, Seconds);
                shift = 1;
            }
            else if (shifted)
                shift = 0;
            plotted.CopyTo(origins, 0);
            double fromCeiling = previousPeak == 0 ? ceiling : plottedCeiling;
            double fromShift = shift;
            window.Motion.Play(this, .22 + .17 * fromShift, t =>
            {
                var ease = MotionTimeline.Ease(t);
                shift = fromShift * (1 - MotionTimeline.Smooth(t));
                plottedCeiling = MotionTimeline.Mix(fromCeiling, ceiling, ease);
                for (int i = 0; i < plotted.Length; i++)
                    plotted[i] = MotionTimeline.Mix(origins[i], samples[i], ease);
                InvalidateVisual();
            });
        }
        return peak;
    }

    // For evenly spaced samples the harmonic mean gives a shared tangent
    // on each slope. Only flatten at a real extremum or a level interval.
    internal static double SlopeHandle(double left, double right) =>
        left * right > 0 ? 2 * left * right / (3 * (left + right)) : 0;

    // The right edge intersects the last cubic at t = 1 - shift.
    internal static double TipHeight(double left, double right, double outgoing, double shift) =>
        MotionTimeline.Mix(right, left, MotionTimeline.Smooth(shift)) + 3 * shift * shift * (1 - shift) * outgoing;

    public override void Render(DrawingContext context)
    {
        const double inset = 7;
        double width = Bounds.Width - 2 * inset, height = Bounds.Height - 2 * inset;
        if (width < 2 || height < 2)
            return;
        double bottom = height + inset;
        context.DrawRectangle(Well, null, new Rect(Bounds.Size), 11, 11);
        context.DrawLine(GridLine, new Point(inset, bottom), new Point(inset + width, bottom));
        for (int i = 0; i <= 3; i++)
        {
            double x = inset + width * i / 3;
            if (i is 1 or 2)
                context.DrawLine(GridLine, new Point(x, inset), new Point(x, bottom));
        }
        for (int i = 1; i <= 2; i++)
        {
            double y = bottom - height * i / 3;
            context.DrawLine(GridLine, new Point(inset, y), new Point(inset + width, y));
        }
        if (peak == 0)
        {
            var restingPoint = new Point(inset + width - 1, bottom);
            context.DrawLine(Zero, new Point(inset, bottom), restingPoint);
            context.DrawEllipse(Halo, null, restingPoint, 5, 5);
            context.DrawEllipse(Teal, null, restingPoint, 2.5, 2.5);
            return;
        }

        Point At(int i)
        {
            double value = i < 0 ? departing : plotted[i];
            return new Point(inset + width * (i + shift) / Seconds, bottom - height * Math.Min(1, value / plottedCeiling));
        }
        var trace = new StreamGeometry();
        var area = new StreamGeometry();
        double tip = bottom;
        using (var line = trace.Open())
        using (var fill = area.Open())
        {
            int start = shift > 0 ? -1 : 0;
            Point previous = At(start);
            double outgoing = 0;
            line.BeginFigure(previous, false);
            fill.BeginFigure(new Point(previous.X, bottom), true);
            fill.LineTo(previous);
            for (int i = start + 1; i <= Seconds; i++)
            {
                Point next = At(i);
                double third = (next.X - previous.X) / 3;
                double incoming = i == Seconds ? 0 : SlopeHandle(next.Y - previous.Y, At(i + 1).Y - next.Y);
                var first = new Point(previous.X + third, previous.Y + outgoing);
                var second = new Point(next.X - third, next.Y - incoming);
                line.CubicBezierTo(first, second, next);
                fill.CubicBezierTo(first, second, next);
                if (i == Seconds)
                    tip = TipHeight(previous.Y, next.Y, outgoing, shift);
                outgoing = incoming;
                previous = next;
            }
            line.EndFigure(false);
            fill.LineTo(new Point(previous.X, bottom));
            fill.EndFigure(true);
        }
        using (context.PushClip(new Rect(inset, 0, width, Bounds.Height)))
        {
            context.DrawGeometry(Area, null, area);
            context.DrawGeometry(null, Trace, trace);
        }
        var end = new Point(inset + width, tip);
        context.DrawEllipse(Halo, null, end, 6, 6);
        context.DrawEllipse(Tip, null, end, 2.8, 2.8);
    }
}
