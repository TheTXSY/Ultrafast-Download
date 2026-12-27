using System.Diagnostics;
using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Interactivity;
using Avalonia.Media.Imaging;
using Avalonia.VisualTree;

namespace Ufd.DesktopSmoke;

public sealed partial class SmokeApp
{
    private static async Task Footprint(Window window, string fixture)
    {
        const double unit = 1048576;
        using var process = Process.GetCurrentProcess();
        var scroll = window.FindControl<ScrollViewer>("Scroll")!;
        var capture = Environment.GetEnvironmentVariable("UFD_FOOTPRINT_CAPTURE");
        T? Lookup<T>(string name) where T : Control => window.GetVisualDescendants().OfType<T>()
            .FirstOrDefault(c => c.IsEffectivelyVisible && (AutomationProperties.GetName(c) == name ||
                c is Button b && Equals(b.Content,name) || c is TextBlock t && t.Text == name));
        async Task Tap(string name)
        {
            var target = await Until(() => Lookup<Button>(name),name);
            target.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            await Task.Delay(400);
        }
        async Task Record(string name)
        {
            await Task.Delay(380);
            AvaloniaHeadlessPlatform.ForceRenderTimerTick(2);
            var nodes = window.GetVisualDescendants().Count();
            var rows = window.GetVisualDescendants().OfType<CheckBox>().Count(c => c.Classes.Contains("asset"));
            process.Refresh();
            Console.WriteLine($"SAMPLE {name} rss={process.WorkingSet64/unit:F1} private={process.PrivateMemorySize64/unit:F1} heap={GC.GetTotalMemory(false)/unit:F1} allocated={GC.GetTotalAllocatedBytes()/unit:F1} peak={process.PeakWorkingSet64/unit:F1} controls={nodes} rows={rows}");
            if (string.IsNullOrEmpty(capture)) return;
            using var image = window.CaptureRenderedFrame() ?? throw new InvalidOperationException("Missing headless frame");
            image.Save(Path.Combine(capture,name+".png"), PngBitmapEncoderOptions.Default);
        }
        await Tap("我同意，开始使用");
        await Until(() => Lookup<TextBlock>("网络状况"),"idle");
        await Record("idle");
        await Tap("设置");
        await Record("settings");
        var options = await Until(() => window.GetVisualDescendants().OfType<Expander>()
            .FirstOrDefault(c => c.IsEffectivelyVisible && Equals(c.Header,"扫描器与会话权限")),"permissions");
        options.IsExpanded = true;
        (await Until(() => Lookup<CheckBox>("允许本次会话访问本地网络"),"loopback")).IsChecked = true;
        await Tap("下载");
        window.GetVisualDescendants().OfType<TextBox>().First(c => AutomationProperties.GetAutomationId(c) == "ufd-link")
            .Text = new Uri(new Uri(fixture),"gallery.html").AbsoluteUri;
        await Tap("识别链接");
        await Until(() => Lookup<CheckBox>("hd.mp4"),"gallery");
        await Record("list");
        await Tap("缩略图视图");
        await Record("grid");
        for (int j = 0; j < 3; j++)
        {
            scroll.Offset = new Vector(0,scroll.Extent.Height);
            await Task.Delay(220);
            await Until(() => Lookup<CheckBox>("asset-0995.txt"), "last grid item");
            scroll.Offset = default;
            await Task.Delay(220);
        }
        await Record("scrolled");
        await Tap("列表视图");
        var search = await Until(() => Lookup<TextBox>("搜索素材"),"search");
        var sw = Stopwatch.StartNew();
        search.Text = "asset-0995";
        await Until(() => Lookup<CheckBox>("asset-0995.txt"),"last match");
        Console.WriteLine($"SEARCH {sw.ElapsedMilliseconds} ms");
        search.Text = "";
        search = null!; // Do not keep the initial page alive across the following awaits.
        await Until(() => Lookup<CheckBox>("hd.mp4"),"restored list");
        var oldLists = new List<WeakReference>();
        for (int i = 0; i < 4; i++)
        {
            oldLists.Add(new WeakReference(Lookup<CheckBox>("hd.mp4")
                ?? throw new InvalidOperationException("First row missing before navigation.")));
            await Tap("下载"); await Tap("设置"); await Tap("素材");
        }
        await Record("returned");
        await Tap("下载");
        await Record("back");
        // Diagnostic only, never call GC.Collect in the application.
        GC.Collect(); GC.WaitForPendingFinalizers(); GC.Collect();
        await Record("retained");
        int retained = oldLists.Count(w => w.IsAlive);
        Console.WriteLine($"Detached rows still reachable after collection: {retained} of {oldLists.Count}");
        Require(retained == 0, "A retired material page is still rooted after collection.");
    }
}
