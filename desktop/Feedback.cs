using System.Diagnostics;
using System.Runtime.InteropServices;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Media;
using static Ufd.Desktop.Design;

namespace Ufd.Desktop;

public partial class MainWindow
{
    private event Action? MotionChanged;

    [DllImport("user32.dll", EntryPoint = "SystemParametersInfoW")]
    private static extern bool SystemParametersInfo(uint action, uint unused, out int value, uint flags);

    private void RefreshMotion()
    {
        // SPI_GETCLIENTAREAANIMATION is read-only and works in remote sessions too.
        bool systemReducesMotion = OperatingSystem.IsWindows() &&
            SystemParametersInfo(0x1042, 0, out int animationsEnabled, 0) && animationsEnabled == 0;
        bool next = systemReducesMotion || settings?["reduced_motion"]?.GetValue<bool>() == true;
        Classes.Set("motion", !next);
        if (next == reduceMotion)
            return;
        reduceMotion = next;
        if (next && page >= 0)
        {
            ++motionGeneration;
            PositionLens(page * tabWidth, tabWidth);
            PageHost.Opacity = 1;
            pagePosition.Y = 0;
            foreach (var job in jobs.Values)
                job.Settle();
        }
        MotionChanged?.Invoke();
    }

    private void Reveal(Control control, double distance = 6)
    {
        if (reduceMotion || !control.IsEffectivelyVisible || TopLevel.GetTopLevel(control) != this)
            return;
        var offset = new TranslateTransform();
        control.RenderTransform = offset;
        long start = Stopwatch.GetTimestamp();
        void Frame(TimeSpan _)
        {
            if (control.RenderTransform != offset)
                return;
            double t = reduceMotion || closing || !control.IsEffectivelyVisible || TopLevel.GetTopLevel(control) != this
                ? 1 : Math.Min(1, Stopwatch.GetElapsedTime(start).TotalSeconds / .22);
            double remaining = Math.Pow(1 - t, 3);
            control.Opacity = 1 - .24 * remaining;
            offset.Y = distance * remaining;
            if (t < 1)
                RequestAnimationFrame(Frame);
        }
        Frame(default);
    }

    private Control Waiting(string text, bool primary = false)
    {
        var ink = primary ? Brushes.White : Teal;
        var bars = new ActivityMark(ink);
        void Update() => bars.Animate(!reduceMotion);
        bars.AttachedToVisualTree += (_, _) => { MotionChanged += Update; Update(); };
        bars.DetachedFromVisualTree += (_, _) => { MotionChanged -= Update; bars.Animate(false); };
        return Row(8, bars, Text(text, 14, ink));
    }

    private void Shortcuts(object? sender, KeyEventArgs e)
    {
        if (!ready || !accepted || closing)
            return;
        var command = OperatingSystem.IsMacOS() ? KeyModifiers.Meta : KeyModifiers.Control;
        if (e.Key == Key.L && e.KeyModifiers == command)
        {
            Navigate(0);
            link.Focus();
            link.SelectAll();
        }
        else if (e.KeyModifiers == KeyModifiers.Alt && e.Key >= Key.D1 && e.Key <= Key.D4)
        {
            int index = (int)e.Key - (int)Key.D1;
            Navigate(index);
            tabs[index].Focus(NavigationMethod.Tab);
        }
        else if (e.Key == Key.Escape && e.KeyModifiers == KeyModifiers.None && Notice.IsVisible)
            Notice.IsVisible = false;
        else
            return;
        e.Handled = true;
    }
}

// An indeterminate activity mark. Only a mounted, busy control requests frames.
internal sealed class ActivityMark(IBrush ink) : Control
{
    private int generation;
    private double phase;
    protected override Size MeasureOverride(Size availableSize) => new(18, 18);
    public void Animate(bool enabled)
    {
        int ticket = ++generation;
        phase = 0;
        InvalidateVisual();
        if (!enabled || TopLevel.GetTopLevel(this) is not { } window)
            return;
        var start = Stopwatch.GetTimestamp();
        void Tick(TimeSpan _)
        {
            if (ticket != generation || TopLevel.GetTopLevel(this) != window)
                return;
            phase = Stopwatch.GetElapsedTime(start).TotalSeconds * 5.4;
            InvalidateVisual();
            window.RequestAnimationFrame(Tick);
        }
        window.RequestAnimationFrame(Tick);
    }
    public override void Render(DrawingContext context)
    {
        for (int i = 0; i < 3; i++)
        {
            double h = 5 + 8 * (.5 + .5 * Math.Sin(phase + i * 1.6));
            context.DrawRectangle(ink, null, new Rect(1 + i * 6, (Bounds.Height - h) / 2, 3, h), 1.5, 1.5);
        }
    }
}
