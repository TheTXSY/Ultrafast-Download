using Avalonia;
using Avalonia.Controls;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.VisualTree;
using static Ufd.Desktop.Design;

namespace Ufd.Desktop;

public partial class MainWindow
{
    // Keep the caption and actions reachable even when a long filename or translation
    // makes the body taller than the screen.
    private Window ToolWindow(string title, double width, double height, bool resizable)
    {
        var screen = Screens.ScreenFromWindow(this);
        if (screen != null)
        {
            width = Math.Min(width, screen.WorkingArea.Width / screen.Scaling - 32);
            height = Math.Min(height, screen.WorkingArea.Height / screen.Scaling - 32);
        }
        var dialog = new Window
        {
            Title = title, Icon = this.Icon, FontFamily = FontFamily,
            Width = Math.Max(420, width), MinWidth = 420, MinHeight = 340,
            WindowDecorations = WindowDecorations.BorderOnly, CanResize = resizable,
            WindowStartupLocation = WindowStartupLocation.CenterOwner
        };
        if (resizable)
            dialog.Height = Math.Max(340, height);
        else
        {
            dialog.MaxHeight = Math.Max(340, height);
            dialog.SizeToContent = SizeToContent.Height;
        }
        dialog.Classes.Set("motion", !reduceMotion);
        TextOptions.SetTextRenderingMode(dialog, TextRenderingMode.Antialias);
        return dialog;
    }

    private static void SetToolContent(Window dialog, string glyph, Control body, Control actions, string closeLabel)
    {
        var close = Button(closeLabel, () => dialog.Close(), "flat");
        SetGlyph(close, "close", closeLabel);
        close.Classes.Add("close");
        close.IsCancel = true;
        var controls = Row(3);
        void ToggleSize() => dialog.WindowState = dialog.WindowState == WindowState.Maximized
            ? WindowState.Normal : WindowState.Maximized;
        if (dialog.CanResize)
        {
            var expand = Button(T("最大化"), ToggleSize, "flat");
            void UpdateSize()
            {
                bool maximized = dialog.WindowState == WindowState.Maximized;
                SetGlyph(expand, maximized ? "restore" : "max", maximized ? T("还原") : T("最大化"));
            }
            UpdateSize();
            dialog.PropertyChanged += (_, change) => { if (change.Property == WindowStateProperty) UpdateSize(); };
            controls.Children.Add(expand);
        }
        controls.Children.Add(close);
        var caption = Columns("*,Auto", SectionTitle(dialog.Title ?? "", glyph), controls);
        caption.Background = Brushes.Transparent;
        caption.PointerPressed += (_, e) =>
        {
            if (!e.GetCurrentPoint(dialog).Properties.IsLeftButtonPressed ||
                e.Source is Visual v && v.GetSelfAndVisualAncestors().OfType<Button>().Any())
                return;
            if (dialog.CanResize && e.ClickCount == 2)
                ToggleSize();
            else
                dialog.BeginMoveDrag(e);
        };
        var scroll = new ScrollViewer
        {
            Content = body, HorizontalScrollBarVisibility = Avalonia.Controls.Primitives.ScrollBarVisibility.Disabled
        };
        var layout = new Grid
        {
            Margin = new Thickness(18, 10, 18, 16),
            RowDefinitions = new RowDefinitions("Auto,*,Auto"), RowSpacing = 12,
            Children = { caption, scroll, actions }
        };
        Grid.SetRow(scroll, 1);
        Grid.SetRow(actions, 2);
        dialog.Content = layout;
    }
}
