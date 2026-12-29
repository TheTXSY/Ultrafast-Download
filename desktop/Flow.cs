using Avalonia;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Layout;
using Avalonia.Media;
using static Ufd.Desktop.Design;

namespace Ufd.Desktop;

public partial class MainWindow
{
    private Window? mini;
    private Action<double, int, double, double>? updateMini;

    private void ShowMini()
    {
        if (mini != null) { mini.Activate(); return; }
        var panel = new Window
        {
            Title = "UFD · " + T("迷你悬浮窗"), Width = 304, Height = 92, Icon = Icon,
            CanResize = false, WindowDecorations = WindowDecorations.BorderOnly,
            WindowStartupLocation = WindowStartupLocation.CenterScreen,
            ShowInTaskbar = false, Topmost = true, ShowActivated = false
        };
        var speed = Text("", 22, Ink, true);
        var count = Text("", 12, Muted);
        var bar = new TransferBar { Height = 5, IsHitTestVisible = false };
        var grip = Stack(2, speed, count);
        grip.Background = Brushes.Transparent;
        grip.Cursor = new Cursor(StandardCursorType.SizeAll);
        grip.PointerPressed += (_,e) =>
        {
            if (e.GetCurrentPoint(grip).Properties.IsLeftButtonPressed) panel.BeginMoveDrag(e);
        };
        var restore = Button(T("返回主窗口"), () =>
        {
            if (WindowState == WindowState.Minimized) WindowState = WindowState.Normal;
            Navigate(0);
            Activate();
            panel.Close();
        }, "flat");
        SetGlyph(restore,"queue",T("返回主窗口"));
        var close = Button(T("关闭"), panel.Close, "flat");
        SetGlyph(close,"close",T("关闭"));
        panel.Content = Stack(9, Columns("*,Auto", grip, Row(3, restore, close)), bar);
        ((Control)panel.Content).Margin = new Thickness(16,9);
        panel.Closed += (_,_) => { mini = null; updateMini = null; };
        panel.Show();
        mini = panel;
        updateMini = (rate, active, received, bytes) =>
        {
            speed.Text = Bytes(rate) + "/s";
            bool known = active > 0 && bytes > 0;
            double share = known ? received / bytes : 0;
            count.Text = active == 0 ? T("当前空闲") : T("{0} 项",active) +
                (known ? $"    ·    {Math.Clamp(share, 0, 1):P0}" : "");
            bar.Set(share, known ? rate / bytes : 0, reduceMotion);
        };
        RefreshMeter();
    }

    // One confirmation for the entire selection, even for hundreds of items.
    private void QueueFlight(Control? sender, int count)
    {
        if (reduceMotion || count < 1 || sender == null || page != 1 || LiveHost.IsVisible ||
            sender.TranslatePoint(new Point(sender.Bounds.Width / 2, 0), Flight) is not { } start ||
            tabs[0].TranslatePoint(new Point(tabs[0].Bounds.Width / 2, tabs[0].Bounds.Height / 2), Flight) is not { } end)
            return;
        var marker = new Border
        {
            Background = Brush.Parse("#225D55"), CornerRadius = new CornerRadius(18),
            BoxShadow = BoxShadows.Parse("0 4 11 0 #48223432"), Padding = new Thickness(12, 7),
            Child = Row(6, Icon("download", Brushes.White, 16), Text("+" + count, 13, Brushes.White, true))
        };
        Flight.Child = marker;
        var shift = new TranslateTransform();
        Flight.RenderTransform = shift;
        Flight.Opacity = 0;
        Motion.Play(Flight, .56, t =>
        {
            double v = MotionTimeline.Smooth(t), u = 1 - v;
            shift.X = u * start.X + v * end.X - 32 - Math.Min(start.X * .45, 94) * 4 * u * v;
            shift.Y = u * start.Y + v * end.Y - 18;
            Flight.Opacity = Math.Clamp(Math.Min(t * 8, (1 - t) * 6), 0, 1);
            if (t >= 1) Flight.Child = null;
        });
    }
}
