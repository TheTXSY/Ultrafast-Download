using System.Runtime.CompilerServices;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Interactivity;
using Avalonia.Media;

namespace Ufd.Desktop;

// Painted inside the template so the wash follows the surface when it scrolls or moves.
public sealed class PressGlaze : Control
{
    private static readonly ConditionalWeakTable<Window, MotionTimeline> DialogClocks = new();
    private static readonly IBrush Jade = Wash(Color.Parse("#367E70"));
    private static readonly IBrush Pearl = Wash(Colors.White);
    private Button? button;
    private MotionTimeline? clock;
    private Point contact;
    private double spread, strength;
    private IPointer? pressedPointer;
    private Key? pressedKey;

    private static IBrush Wash(Color ink) => new RadialGradientBrush
    {
        GradientStops = new GradientStops { new GradientStop(ink, 0), new GradientStop(ink, .40),
            new GradientStop(Color.FromArgb(0, ink.R, ink.G, ink.B), 1) }
    };

    public PressGlaze() => IsHitTestVisible = false;

    protected override void OnAttachedToVisualTree(VisualTreeAttachmentEventArgs e)
    {
        base.OnAttachedToVisualTree(e);
        button = TemplatedParent as Button;
        if (button == null)
            return;
        button.AddHandler(PointerPressedEvent, Press, RoutingStrategies.Tunnel, handledEventsToo: true);
        button.AddHandler(PointerReleasedEvent, ReleasePointer, RoutingStrategies.Tunnel, handledEventsToo: true);
        button.PointerCaptureLost += CaptureLost;
        button.AddHandler(KeyDownEvent, KeyPress, RoutingStrategies.Tunnel, handledEventsToo: true);
        button.AddHandler(KeyUpEvent, KeyRelease, RoutingStrategies.Tunnel, handledEventsToo: true);
        button.LostFocus += FocusLost;
    }

    protected override void OnDetachedFromVisualTree(VisualTreeAttachmentEventArgs e)
    {
        if (button != null)
        {
            button.RemoveHandler(PointerPressedEvent, Press);
            button.RemoveHandler(PointerReleasedEvent, ReleasePointer);
            button.PointerCaptureLost -= CaptureLost;
            button.RemoveHandler(KeyDownEvent, KeyPress);
            button.RemoveHandler(KeyUpEvent, KeyRelease);
            button.LostFocus -= FocusLost;
        }
        clock?.Cancel(this);
        button = null;
        clock = null;
        pressedPointer = null;
        pressedKey = null;
        strength = 0;
        base.OnDetachedFromVisualTree(e);
    }

    private void Press(object? sender, PointerPressedEventArgs e)
    {
        if (pressedPointer == null && pressedKey == null && e.GetCurrentPoint(this).Properties.IsLeftButtonPressed &&
            Start(e.GetPosition(this)))
            pressedPointer = e.Pointer;
    }

    private void KeyPress(object? sender, KeyEventArgs e)
    {
        if (pressedPointer == null && pressedKey == null && button?.IsFocused == true && e.KeyModifiers == KeyModifiers.None &&
            e.Key is Key.Space or Key.Enter && Start(new Point(Bounds.Width / 2, Bounds.Height / 2)))
            pressedKey = e.Key;
    }

    private void ReleasePointer(object? sender, PointerReleasedEventArgs e)
    {
        if (pressedPointer == e.Pointer && !e.GetCurrentPoint(this).Properties.IsLeftButtonPressed)
            Release();
    }

    private void CaptureLost(object? sender, PointerCaptureLostEventArgs e)
    {
        if (pressedPointer == e.Pointer)
            Release();
    }

    private void KeyRelease(object? sender, KeyEventArgs e)
    {
        if (pressedKey == e.Key)
            Release();
    }

    private void FocusLost(object? sender, RoutedEventArgs e)
    {
        if (pressedKey.HasValue)
            Release();
    }

    private bool Start(Point point)
    {
        if (button?.IsEffectivelyEnabled != true || TopLevel.GetTopLevel(this) is not Window window ||
            !window.Classes.Contains("motion"))
            return false;
        clock ??= window is MainWindow main ? main.Motion : DialogClocks.GetValue(window, w => new MotionTimeline(w));
        // A second press can land while the first wash is still receding.
        // Continue from that paint instead of flashing back to a small dot.
        bool returning = clock.IsMoving(this) && strength > 0;
        var origin = returning ? contact : point;
        double from = returning ? spread : .18, alpha = returning ? strength : .62;
        clock.Play(this, .16, t =>
        {
            double ease = returning ? MotionTimeline.Smooth(t) : MotionTimeline.Ease(t);
            contact = origin + (point - origin) * ease;
            spread = MotionTimeline.Mix(from, .66, ease);
            strength = MotionTimeline.Mix(alpha, 1, ease);
            InvalidateVisual();
        });
        return true;
    }

    private void Release()
    {
        pressedPointer = null;
        pressedKey = null;
        double from = spread, alpha = strength;
        clock?.Play(this, .24, t =>
        {
            double ease = MotionTimeline.Smooth(t);
            spread = MotionTimeline.Mix(from, 1, ease);
            strength = MotionTimeline.Mix(alpha, 1, t) * (1 - ease);
            InvalidateVisual();
        });
    }

    public override void Render(DrawingContext context)
    {
        if (strength <= 0 || button == null)
            return;
        var rect = new Rect(Bounds.Size);
        double radius = 5 + Math.Min(72, rect.Width) * spread;
        bool light = button.Classes.Contains("primary") || button.Classes.Contains("nav");
        using var clip = context.PushClip(new RoundedRect(rect, button.Classes.Contains("nav") ? 18 : button.CornerRadius.TopLeft));
        using var fade = context.PushOpacity((light ? .24 : .16) * strength);
        context.DrawEllipse(light ? Pearl : Jade, null, contact, radius, radius);
    }
}
