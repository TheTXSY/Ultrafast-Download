using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Input;
using Avalonia.Media.Imaging;
using Avalonia.VisualTree;
using static Ufd.Desktop.Localization;

namespace Ufd.DesktopSmoke;

public sealed partial class SmokeApp
{
    // Explicit opt-in. Run only in the disposable store created by smoke_headless.py.
    private static async Task CheckInstall(Window window, string data)
    {
        CheckInstallStatus();
        Button? ButtonNamed(string name) => window.GetVisualDescendants().OfType<Button>().FirstOrDefault(b =>
            b.IsEffectivelyVisible && (AutomationProperties.GetName(b) == T(name) || Equals(b.Content, T(name))));
        async Task Press(string name) => await Click(window, await Until(() => ButtonNamed(name), name), false);
        await Press("设置");
        await Press("组件与连接");
        await Press("转码与剪辑");
        var strip = window.FindControl<Border>("SetupHost")!;
        var cancel = await Until(() => ButtonNamed("取消安装") is { IsEnabled: true } b ? b : null, "cancel");
        var point = cancel.TranslatePoint(new Point(10, 10), window)!.Value;
        window.MouseMove(point);
        window.MouseDown(point, MouseButton.Left);
        window.MouseUp(point, MouseButton.Left);
        await Until(() => !strip.IsVisible && ButtonNamed("转码与剪辑")?.IsEnabled == true ? window : null, "cancelled");
        Require(window.FindControl<TextBlock>("NoticeText")!.Text == T("安装已取消"), "Missing cancellation notice.");
        await Press("转码与剪辑");
        await Until(() => strip.IsVisible ? strip : null, "install feedback");
        string Read(string name) => strip.GetVisualDescendants().OfType<TextBlock>().First(c => c.Name == name).Text ?? "";
        await Press("下载");
        Require(strip.IsVisible, "Navigation hid an active install.");
        var seen = new HashSet<string>();
        bool advanced = false;
        var first = Read("InstallElapsed");
        var notice = window.FindControl<TextBlock>("NoticeText")!;
        window.Width = 460;
        for (int i = 0; strip.IsVisible && i < 10000; i++)
        {
            string stage = Read("InstallStage");
            advanced |= Read("InstallElapsed") != first;
            if (seen.Add(stage))
            {
                Console.WriteLine($"{stage}  {Read("InstallDetail")}  {Read("InstallElapsed")}");
                if (Environment.GetEnvironmentVariable("UFD_TEST_FOCUS_CAPTURES") is { Length: > 0 } dest)
                {
                    using var shot = window.CaptureRenderedFrame()!;
                    shot.Save(Path.Combine(dest, $"install-{seen.Count}.png"), PngBitmapEncoderOptions.Default);
                }
            }
            if (i == 90) window.Width = 1110;
            await Task.Delay(25);
        }
        Require(!strip.IsVisible && strip.Child == null && advanced, $"Progress did not finish. {notice.Text}");
        Require(seen.Any(s => s.Contains(T("解压并校验组件"))) &&
            notice.Text == T("音视频转码与剪辑已就绪。"), $"Missing unpack or completion. {notice.Text}");
        Require(Directory.GetFiles(Path.Combine(data, "components"), "ff*.exe", SearchOption.AllDirectories).Length == 3,
            "Expected all three checked FFmpeg programs.");
        await Press("设置");
        await Press("校验转码组件");
        await Until(() => !strip.IsVisible && ButtonNamed("校验转码组件")?.IsEnabled == true ? window : null, "recheck");
        Console.WriteLine("PASS live cancellation, retry, page change, elapsed, extraction, completion and recheck.");
    }
}
