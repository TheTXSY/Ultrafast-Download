using Avalonia;
using Avalonia.Controls.ApplicationLifetimes;
using Avalonia.Markup.Xaml;
using Avalonia.Styling;

namespace Ufd.Desktop;

internal static class Program
{
    [STAThread]
    public static int Main(string[] args)
    {
        var mode = Argument(args, "--renderer") ?? "auto";
        if (mode is not ("auto" or "vulkan" or "software"))
            return 2;
        var software = mode == "software";
        var strict = mode == "vulkan";
        return AppBuilder.Configure<App>()
            .UsePlatformDetect()
            .With(new Win32PlatformOptions
            {
                RenderingMode = software ? [Win32RenderingMode.Software] : strict ?
                    [Win32RenderingMode.Vulkan] : [Win32RenderingMode.Vulkan, Win32RenderingMode.Software]
            })
            .With(new X11PlatformOptions
            {
                RenderingMode = software ? [X11RenderingMode.Software] : strict ?
                    [X11RenderingMode.Vulkan] : [X11RenderingMode.Vulkan, X11RenderingMode.Software]
            })
            .With(new AvaloniaNativePlatformOptions
            {
                RenderingMode = software ? [AvaloniaNativeRenderingMode.Software] :
                    [AvaloniaNativeRenderingMode.Metal, AvaloniaNativeRenderingMode.Software]
            })
            .StartWithClassicDesktopLifetime(args);
    }

    internal static string? Argument(string[] args, string name)
    {
        var i = Array.IndexOf(args, name);
        return i >= 0 && i + 1 < args.Length ? args[i + 1] : null;
    }
}

public class App : Application
{
    public override void Initialize()
    {
        RequestedThemeVariant = ThemeVariant.Light;
        AvaloniaXamlLoader.Load(this);
    }

    public override void OnFrameworkInitializationCompleted()
    {
        if (ApplicationLifetime is IClassicDesktopStyleApplicationLifetime desktop)
            desktop.MainWindow = new MainWindow(Program.Argument(desktop.Args ?? [], "--data-dir"));
        base.OnFrameworkInitializationCompleted();
    }
}
