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
    private static readonly IBrush Snow = Brush.Parse("#EDF9F7"), Mist = Brush.Parse("#B9D3D4"),
        Jade = Brush.Parse("#A8E5D2"), Idle = Brush.Parse("#A5BABC");
    private readonly TextBlock rate = Reading("0 B/s", 36);
    private readonly TextBlock peak = Reading("0 B/s", 18);
    private readonly TextBlock count = Reading(T("0 项"), 18);
    private readonly TextBlock state = Text(T("当前空闲"), 12, Mist);
    private readonly Border indicator = new() { Width = 6, Height = 6, CornerRadius = new(3) };
    private readonly NetworkTrend trend = new() { Height = 77, IsHitTestVisible = false };
    private readonly StackPanel environment = Stack(7);
    private readonly TextBlock environmentStatus = Text("", 13, Mist);

    public NetworkDashboard()
    {
        AutomationProperties.SetName(this, T("网络状况"));
        AutomationProperties.SetAutomationId(rate, "ufd-speed");
        AutomationProperties.SetAutomationId(peak, "ufd-network-peak");
        AutomationProperties.SetAutomationId(count, "ufd-network-downloads");
        AutomationProperties.SetAutomationId(trend, "ufd-network-trend");
        BorderBrush = Brush.Parse("#38615E");
        BorderThickness = new Thickness(1);
        CornerRadius = new CornerRadius(20);
        BoxShadow = BoxShadows.Parse("0 5 18 0 #18172E34");
        Background = new LinearGradientBrush
        {
            StartPoint = new RelativePoint(0, 0, RelativeUnit.Relative),
            EndPoint = new RelativePoint(1, 1, RelativeUnit.Relative),
            GradientStops = [new GradientStop(Color.Parse("#152D32"), 0),
                new GradientStop(Color.Parse("#21474A"), .62), new GradientStop(Color.Parse("#254958"), 1)]
        };
        var badge = new Border
        {
            Padding = new Thickness(10, 5),
            CornerRadius = new CornerRadius(12),
            Background = Brush.Parse("#1FFFFFFF"),
            Child = Row(6, indicator, state)
        };
        var heading = Columns("*,Auto", Row(8, Icon("pulse", Jade, 17), Text(T("网络状况"), 15, Snow, true)), badge);
        var current = Stack(3, Text(T("当前下载速率"), 12, Mist), rate);
        current.VerticalAlignment = VerticalAlignment.Center;
        var chart = Stack(4, trend, Columns("*,Auto", Text(T("30 秒前"), 11, Mist), Text(T("现在"), 11, Mist)));
        var stats = Stack(7, Stack(0, Text(T("30 秒峰值"), 12, Mist), peak),
            Stack(0, Text(T("下载中的任务"), 12, Mist), count));
        stats.VerticalAlignment = VerticalAlignment.Center;
        var metrics = Columns("192,*,126", current, chart, stats);
        metrics.RowDefinitions = new RowDefinitions("Auto,Auto");
        AutomationProperties.SetAutomationId(environmentStatus, "ufd-environment-report");
        AutomationProperties.SetLiveSetting(environmentStatus, AutomationLiveSetting.Polite);
        environmentStatus.IsVisible = false;
        Child = Stack(12, heading, metrics, environment);
        bool? compact = null;
        SizeChanged += (_, e) =>
        {
            bool narrow = e.NewSize.Width < 660;
            if (narrow == compact)
                return;
            compact = narrow;
            Padding = narrow ? new Thickness(16, 12) : new Thickness(22, 13, 22, 14);
            rate.FontSize = narrow ? 31 : 36;
            metrics.ColumnDefinitions = new ColumnDefinitions(narrow ? "*,Auto" : "192,*,126");
            metrics.ColumnSpacing = narrow ? 12 : 22;
            metrics.RowSpacing = narrow ? 10 : 0;
            Grid.SetColumn(stats, narrow ? 1 : 2);
            Grid.SetColumn(chart, narrow ? 0 : 1);
            Grid.SetColumnSpan(chart, narrow ? 2 : 1);
            Grid.SetRow(chart, narrow ? 1 : 0);
        };
        Padding = new Thickness(22, 13, 22, 14);
    }

    public void AddEnvironmentButton(Button button)
    {
        button.HorizontalAlignment = HorizontalAlignment.Left;
        environment.Children.Add(button);
        environment.Children.Add(environmentStatus);
    }

    public void ShowEnvironment(string details)
    {
        environmentStatus.Text = details;
        environmentStatus.IsVisible = true;
    }

    public bool Update(double speed, int downloading, bool online, bool animate)
    {
        double maximum = trend.Sample(speed, animate);
        rate.Text = Bytes(speed) + "/s";
        peak.Text = Bytes(maximum) + "/s";
        count.Text = T("{0} 项", downloading);
        state.Text = !online ? T("核心已断开") : speed > 0 ? T("正在接收") : downloading > 0 ? T("等待数据") : T("当前空闲");
        indicator.Background = speed > 0 ? Jade : Idle;
        return maximum > 0;
    }

    private static TextBlock Reading(string value, double size)
    {
        var label = Text(value, size, Snow, true);
        label.TextWrapping = TextWrapping.NoWrap;
        label.FontFamily = new FontFamily("Segoe UI, sans-serif");
        return label;
    }
}

internal sealed class NetworkTrend : Control
{
    private const int Seconds = 30;
    private readonly double[] samples = new double[Seconds + 1];
    private long second = -1;
    private double peak, plottedEnd, plottedCeiling = 1;
    private int generation;
    private static readonly Pen GridLine = new(Brush.Parse("#26BFE2E1"), 1);
    private static readonly Pen Trace = new(
        new LinearGradientBrush
        {
            EndPoint = new RelativePoint(1, 0, RelativeUnit.Relative),
            GradientStops = [new GradientStop(Color.Parse("#84CBB6"), 0),
                new GradientStop(Color.Parse("#A8DFD5"), .62), new GradientStop(Color.Parse("#B9E9FF"), 1)]
        }, 2.2, lineCap: PenLineCap.Round);
    private static readonly IBrush Area = new LinearGradientBrush
    {
        EndPoint = new RelativePoint(0, 1, RelativeUnit.Relative),
        GradientStops = [new GradientStop(Color.Parse("#65AEE0DD"), 0),
            new GradientStop(Color.Parse("#008ACDCA"), 1)]
    };
    private static readonly IBrush Halo = Brush.Parse("#33A8E7FF"), Tip = Brush.Parse("#E2F8FF");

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
        double ceiling = Math.Max(1, peak * 1.12), end = samples[^1];
        if (!animate || !IsEffectivelyVisible || TopLevel.GetTopLevel(this) is not { } window)
        {
            ++generation;
            if (shifted || increased || plottedCeiling != ceiling || plottedEnd != end)
            {
                plottedCeiling = ceiling;
                plottedEnd = end;
                InvalidateVisual();
            }
        }
        else if (shifted || increased)
        {
            int ticket = ++generation;
            double fromCeiling = plottedCeiling, fromEnd = elapsed > 0 ? samples[^2] : plottedEnd;
            if (previousPeak == 0)
                fromCeiling = ceiling;
            long start = Stopwatch.GetTimestamp();
            void Frame(TimeSpan _)
            {
                if (ticket != generation)
                    return;
                double t = IsEffectivelyVisible && TopLevel.GetTopLevel(this) == window
                    ? Math.Min(1, Stopwatch.GetElapsedTime(start).TotalSeconds / .24) : 1;
                double ease = 1 - Math.Pow(1 - t, 3);
                plottedCeiling = fromCeiling + (ceiling - fromCeiling) * ease;
                plottedEnd = fromEnd + (end - fromEnd) * ease;
                InvalidateVisual();
                if (t < 1)
                    window.RequestAnimationFrame(Frame);
            }
            Frame(default);
        }
        return peak;
    }

    public override void Render(DrawingContext context)
    {
        const double inset = 7;
        double width = Bounds.Width - 2 * inset, height = Bounds.Height - 2 * inset;
        if (width < 2 || height < 2)
            return;
        double bottom = height + inset;
        for (int i = 0; i <= 3; i++)
        {
            double y = inset + height * i / 3;
            context.DrawLine(GridLine, new Point(inset, y), new Point(inset + width, y));
        }
        for (int i = 0; i <= 6; i++)
        {
            double x = inset + width * i / 6;
            context.DrawLine(GridLine, new Point(x, inset), new Point(x, bottom));
        }
        if (peak == 0)
            return;

        Point At(int i)
        {
            double value = i == Seconds ? plottedEnd : samples[i];
            return new Point(inset + width * i / Seconds, bottom - height * Math.Min(1, value / plottedCeiling));
        }
        var trace = new StreamGeometry();
        var area = new StreamGeometry();
        using (var line = trace.Open())
        using (var fill = area.Open())
        {
            Point previous = At(0);
            line.BeginFigure(previous, false);
            fill.BeginFigure(new Point(inset, bottom), true);
            fill.LineTo(previous);
            for (int i = 1; i <= Seconds; i++)
            {
                Point next = At(i);
                double third = (next.X - previous.X) / 3;
                var first = new Point(previous.X + third, previous.Y);
                var second = new Point(next.X - third, next.Y);
                line.CubicBezierTo(first, second, next);
                fill.CubicBezierTo(first, second, next);
                previous = next;
            }
            line.EndFigure(false);
            fill.LineTo(new Point(inset + width, bottom));
            fill.EndFigure(true);
        }
        context.DrawGeometry(Area, null, area);
        context.DrawGeometry(null, Trace, trace);
        context.DrawEllipse(Halo, null, At(Seconds), 6, 6);
        context.DrawEllipse(Tip, null, At(Seconds), 2.8, 2.8);
    }
}
