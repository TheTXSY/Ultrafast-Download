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
        Motion.SetReduced(next);
        if (liveWeb is { } browser)
        {
            browser.ReducedMotion = next;
            Do(browser.SyncMotionAsync);
        }
        MotionChanged?.Invoke();
    }

    private void Reveal(Control control, double distance = 6, double delay = 0, bool horizontal = false)
    {
        if (reduceMotion || !control.IsEffectivelyVisible || TopLevel.GetTopLevel(control) != this)
            return;
        bool interrupted = Motion.IsMoving(control);
        var offset = control.RenderTransform as TranslateTransform ?? new TranslateTransform();
        control.RenderTransform = offset;
        double x = interrupted ? offset.X : horizontal ? distance : 0;
        double y = interrupted ? offset.Y : horizontal ? 0 : distance;
        double opacity = interrupted ? control.Opacity : .86;
        Motion.Play(control, .23 + delay, t =>
        {
            double progress = Math.Clamp((t * (.23 + delay) - delay) / .23, 0, 1);
            double ease = MotionTimeline.Ease(progress);
            control.Opacity = MotionTimeline.Mix(opacity, 1, ease);
            offset.X = x * (1 - ease);
            offset.Y = y * (1 - ease);
        });
    }

    private void RevealRows(Panel rows, int start = 0)
    {
        for (int i = start; i < Math.Min(start + 5, rows.Children.Count); i++)
            Reveal(rows.Children[i], 5, .012 * (i - start));
    }

    private Control Waiting(string text, bool primary = false)
    {
        var ink = primary ? Brushes.White : Teal;
        return Row(8, Activity(ink), Text(text, 14, ink));
    }

    private ActivityMark Activity(IBrush ink)
    {
        var bars = new ActivityMark(ink);
        bool inView = true;
        void Update() => bars.Animate(!reduceMotion && inView && bars.IsEffectivelyVisible && !closing);
        bars.EffectiveViewportChanged += (_, e) =>
        {
            inView = e.EffectiveViewport.Intersects(new Rect(bars.Bounds.Size));
            Update();
        };
        bars.AttachedToVisualTree += (_, _) => { MotionChanged += Update; Update(); };
        bars.DetachedFromVisualTree += (_, _) => { MotionChanged -= Update; bars.Animate(false); };
        return bars;
    }

    private void Shortcuts(object? sender, KeyEventArgs e)
    {
        if (!ready || !accepted || closing)
            return;
        var command = OperatingSystem.IsMacOS() ? KeyModifiers.Meta : KeyModifiers.Control;
        if (e.Key == Key.F && e.KeyModifiers == command && !LiveHost.IsVisible)
        {
            if (page == 0) ToggleQueueSearch(true);
            else if (page == 1 && materialSearch is { } search && search.Parent is Control { IsEffectivelyVisible: true })
            {
                search.IsVisible = true;
                Scroll.Offset = default;
                search.Focus();
                search.SelectAll();
                Avalonia.Threading.Dispatcher.UIThread.Post(() =>
                {
                    if (search == materialSearch && search.IsVisible) search.BringIntoView();
                }, Avalonia.Threading.DispatcherPriority.Loaded);
            }
            else return;
        }
        else if (e.Key == Key.Escape && e.KeyModifiers == KeyModifiers.None && page == 0 && queueSearch.IsVisible)
        {
            ToggleQueueSearch(false);
            searchToggle?.Focus(NavigationMethod.Tab);
        }
        else if (e.Key == Key.Escape && page == 1 && materialSearch is { IsFocused: true } field && !string.IsNullOrEmpty(field.Text))
            field.Text = "";
        else if (e.Key == Key.L && e.KeyModifiers == command)
        {
            Navigate(0);
            link.Focus();
            link.SelectAll();
        }
        else if (e.KeyModifiers == KeyModifiers.Alt && e.Key >= Key.D1 && e.Key <= Key.D5)
        {
            int index = (int)e.Key - (int)Key.D1;
            Navigate(index);
            tabs[index].Focus(NavigationMethod.Tab);
        }
        else if (e.Key == Key.Escape && e.KeyModifiers == KeyModifiers.None && Notice.IsVisible)
            DismissNotice();
        else
            return;
        e.Handled = true;
    }
}

// Measure the complete message while its share of the page opens or closes.
// Translated notifications can wrap to more than one line.
public sealed class NoticeSlot : Decorator
{
    public double Fraction { get; private set; }

    public void SetFraction(double value)
    {
        Fraction = Math.Clamp(value, 0, 1);
        Opacity = Fraction;
        InvalidateMeasure();
    }

    protected override Size MeasureOverride(Size availableSize)
    {
        if (Child == null)
            return default;
        Child.Measure(new Size(availableSize.Width, double.PositiveInfinity));
        return new Size(Child.DesiredSize.Width, Math.Ceiling(Child.DesiredSize.Height * Fraction));
    }

    protected override Size ArrangeOverride(Size finalSize)
    {
        if (Child is { } content)
            content.Arrange(new Rect(0, finalSize.Height - content.DesiredSize.Height, finalSize.Width, content.DesiredSize.Height));
        return finalSize;
    }
}

// An indeterminate activity mark. Only a mounted, busy control requests frames.
internal sealed class ActivityMark(IBrush ink) : Control
{
    private int generation;
    private double phase;
    private bool running;
    protected override Size MeasureOverride(Size availableSize) => new(18, 18);
    public void Animate(bool enabled)
    {
        var window = TopLevel.GetTopLevel(this);
        enabled = enabled && window != null;
        if (running == enabled)
            return;
        running = enabled;
        int ticket = ++generation;
        phase = 0;
        InvalidateVisual();
        if (!enabled || window == null)
            return;
        var start = Stopwatch.GetTimestamp();
        void Tick(TimeSpan _)
        {
            if (ticket != generation || TopLevel.GetTopLevel(this) != window)
                return;
            if (!IsEffectivelyVisible)
            {
                Animate(false);
                return;
            }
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
