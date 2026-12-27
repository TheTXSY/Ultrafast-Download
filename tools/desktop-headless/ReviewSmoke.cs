using System.Diagnostics;
using System.Text.Json.Nodes;
using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Input;
using Avalonia.Interactivity;
using Avalonia.Media.Imaging;
using Avalonia.VisualTree;
using Ufd.Desktop;

namespace Ufd.DesktopSmoke;

public sealed partial class SmokeApp
{
    private static async Task CheckReview(Window window, string fixture, string data)
    {
        Task<T> Find<T>(string name) where T : Control => Until(() =>
            window.GetVisualDescendants().OfType<T>().FirstOrDefault(c => c.IsEffectivelyVisible &&
            (AutomationProperties.GetName(c) == name || c is Button b && Equals(b.Content,name) || c is TextBlock t && t.Text == name)), name);
        async Task Press(string name) => await Click(window,await Find<Button>(name),false);
        async Task Inspect(string page)
        {
            await Press("下载");
            var input = await Until(() => window.GetVisualDescendants().OfType<TextBox>()
                .FirstOrDefault(c => AutomationProperties.GetAutomationId(c) == "ufd-link"),"link input");
            input.Text = new Uri(new Uri(fixture),page).AbsoluteUri;
            await Press("识别链接");
        }
        Require(MainWindow.Expired("https://example.org/media?Expires=1700000000",1800000000)
            && !MainWindow.Expired("https://example.org/media?expires=300",1800000000)
            && MainWindow.Expired("https://example.org/media?X-Amz-Date=20240101T000000Z&X-Amz-Expires=300",1800000000),
            "Expiry dates and relative TTLs were confused.");
        foreach (var phase in new[]{"complete","quarantined","awaiting-scan","verifying","paused","failed","downloading"})
            Require(MainWindow.BatchEligible(phase,"","retry") == (phase == "failed") &&
                MainWindow.BatchEligible(phase,"","resume") == (phase == "paused") &&
                !MainWindow.BatchEligible(phase,"https://example.org/","retry"), "Wrong batch scope.");
        await Press("我同意，开始使用");
        await Press("设置");
        var options = await Until(() => window.GetVisualDescendants().OfType<Expander>()
            .FirstOrDefault(c => Equals(c.Header,"扫描器与会话权限") && c.IsEffectivelyVisible),"permissions");
        options.IsExpanded = true;
        (await Find<CheckBox>("允许本次会话访问本地网络")).IsChecked = true;
        await Inspect("gallery.html");
        await Find<CheckBox>("hd.mp4");
        await Find<TextBlock>("同一播放器 · 2 个版本");
        var rows = window.GetVisualDescendants().OfType<CheckBox>().Where(c => c.Classes.Contains("asset")).ToArray();
        Require(rows.Length is > 0 and <= 32, $"Expected a bounded viewport, found {rows.Length}");
        await Press("选择配套文件");
        Require((await Find<CheckBox>("art.png")).IsChecked == true && (await Find<CheckBox>("fr.vtt")).IsChecked == true &&
            (await Find<CheckBox>("sd.mp4")).IsChecked == false, "Companion selection included another variant.");
        await Press("缩略图视图");
        await Find<Button>("列表视图");
        var thumb = await Until(() => window.GetVisualDescendants().OfType<Image>()
            .FirstOrDefault(i => i.IsEffectivelyVisible && i.Source is Bitmap), "inspected still");
        if (Environment.GetEnvironmentVariable("UFD_TEST_DASHBOARD_CAPTURES") is { Length: > 0 } dest)
        {
            await Task.Delay(300);
            using var shot = window.CaptureRenderedFrame()!;
            shot.Save(Path.Combine(dest,"gallery.png"), PngBitmapEncoderOptions.Default);
        }
        await Press("列表视图");
        var hd = await Find<CheckBox>("hd.mp4");
        hd.Focus();
        window.KeyPress(Key.Down,RawInputModifiers.Shift,PhysicalKey.ArrowDown,"ArrowDown");
        window.KeyRelease(Key.Down,RawInputModifiers.Shift,PhysicalKey.ArrowDown,"ArrowDown");
        await Until(() => window.GetVisualDescendants().OfType<CheckBox>()
            .FirstOrDefault(c => AutomationProperties.GetName(c) == "sd.mp4" && c.IsChecked == true),"keyboard range");
        await Press("已选");
        Require(window.GetVisualDescendants().OfType<CheckBox>().Count(c => c.Classes.Contains("asset")) == 4,
            "Lost checked rows in gallery or keyboard selection.");
        await Press("全部");
        var scroll = window.FindControl<ScrollViewer>("Scroll")!;
        await Task.Delay(280);
        scroll.Offset = new Vector(0,scroll.Extent.Height);
        var tail = await Find<CheckBox>("asset-0995.txt");
        Require(window.GetVisualDescendants().OfType<CheckBox>().Count(c => c.Classes.Contains("asset")) <= 36,
            "Reaching the last item materialized too many rows.");
        tail.IsChecked = true;
        tail.Focus();
        async Task Jump(Key key, PhysicalKey physical, string title)
        {
            window.KeyPress(key, RawInputModifiers.None, physical, key.ToString());
            window.KeyRelease(key, RawInputModifiers.None, physical, key.ToString());
            await Until(() => window.GetVisualDescendants().OfType<CheckBox>().FirstOrDefault(c =>
                c.IsFocused && AutomationProperties.GetName(c) == title && c.TranslatePoint(default, scroll) is { } point &&
                point.Y >= -2 && point.Y < scroll.Bounds.Height), $"keyboard jump to {title}");
        }
        await Jump(Key.Home, PhysicalKey.Home, "hd.mp4");
        await Jump(Key.End, PhysicalKey.End, "asset-0995.txt");
        await Press("返回顶部");
        await Find<CheckBox>("hd.mp4");
        await Press("已选");
        Require((await Find<CheckBox>("asset-0995.txt")).IsChecked == true, "Lost a selection outside the viewport.");
        await Press("全部");
        window.KeyPress(Key.F, RawInputModifiers.Control, PhysicalKey.F, "f");
        window.KeyRelease(Key.F, RawInputModifiers.Control, PhysicalKey.F, "f");
        var search = await Find<TextBox>("搜索素材");
        Require(search.IsFocused, "Search shortcut missed the asset field.");
        var sw = Stopwatch.StartNew();
        search.Text = "asset-0995";
        await Find<CheckBox>("asset-0995.txt");
        Console.WriteLine($"PASS searched 1,000 assets in {sw.ElapsedMilliseconds} ms including debounce, RSS {Environment.WorkingSet/1048576} MiB in headless process.");
        window.KeyPress(Key.Escape, RawInputModifiers.None, PhysicalKey.Escape, "Escape");
        window.KeyRelease(Key.Escape, RawInputModifiers.None, PhysicalKey.Escape, "Escape");
        await Find<CheckBox>("hd.mp4");
        Require(string.IsNullOrEmpty(search.Text), "Escape did not clear asset search.");
        await Inspect("batch.html");
        (await Find<CheckBox>("ready.txt")).IsChecked = true;
        (await Find<CheckBox>("late.txt")).IsChecked = true;
        await Press("下载所选");
        await Find<TextBlock>("1 项未加入队列");
        var files = Path.Combine(data,"Downloads");
        await Until(() => File.Exists(Path.Combine(files,"ready.txt")) ? window : null, "first successful download");
        Require(!File.Exists(Path.Combine(files,"late.txt")), "Ambiguous choice was accepted.");
        await Press("仅重试失败项");
        await Until(() => File.Exists(Path.Combine(files,"late.txt")) ? window : null, "retry delivery");
        Console.WriteLine("PASS matching, keyboard navigation, isolated retry and unchanged first output.");

        await Inspect("jobs.html");
        foreach (var title in new[]{"first.bin","second.bin","offline.txt"})
            (await Find<CheckBox>(title)).IsChecked = true;
        await Press("下载所选");
        await Press("查看队列");
        var menu = (MenuFlyout)(await Find<Button>("批量操作")).Flyout!;
        void Batch(string name) => menu.ItemsSource!.Cast<MenuItem>().Single(i => Equals(i.Header,name))
            .RaiseEvent(new RoutedEventArgs(MenuItem.ClickEvent));
        int Count(string status) => window.GetVisualDescendants().OfType<TextBlock>()
            .Count(t => t.IsEffectivelyVisible && t.Text == status);
        await Until(() => Count("下载中") == 2 && Count("未完成") == 1 ? window : null,"two active, one failed");
        Batch("暂停全部");
        await Until(() => Count("已暂停") == 2 && Count("未完成") == 1 ? window : null,"batch pause");
        File.WriteAllText(Path.Combine(data,"retry-now"),"1");
        Batch("仅重试失败项");
        await Until(() => File.Exists(Path.Combine(files,"offline.txt")) ? window : null,"failed job retry");
        Require(Count("已暂停") == 2, "Retry unexpectedly resumed paused jobs.");
        Batch("继续已暂停任务");
        await Until(() => File.Exists(Path.Combine(files,"first.bin")) && File.Exists(Path.Combine(files,"second.bin"))
            ? window : null,"both transfers resumed");
        Console.WriteLine("PASS pause and resume two real transfers, retry a third failed item independently.");
        var main = (MainWindow)window;
        for (int i = 0; i < 50; i++)
            main.PutJob(new JsonObject { ["id"] = $"job{i}", ["path"] = $"history-{i:00}.zip", ["phase"] = "complete" });
        await Task.Delay(450);
        await Find<TextBlock>("history-49.zip");
        await Press("下一页");
        await Find<TextBlock>("history-37.zip");
        Require(window.GetVisualDescendants().OfType<Border>().Count(b => b.Classes.Contains("queueEntry")) == 12,
            "Too many task cards attached.");
        main.PutJob(new JsonObject { ["id"] = "job0", ["phase"] = "paused", ["received"] = 42d });
        window.KeyPress(Key.F, RawInputModifiers.Control, PhysicalKey.F, "f");
        window.KeyRelease(Key.F, RawInputModifiers.Control, PhysicalKey.F, "f");
        var q = await Find<TextBox>("搜索任务");
        Require(q.IsFocused, "Queue shortcut missed the search field.");
        q.Text = "HISTORY-00";
        await Find<TextBlock>("history-00.zip");
        Require(Count("已暂停") == 1, "Missed off-page job update.");
        main.RemoveJob("job0");
        await Find<TextBlock>("没有匹配的任务");
        window.KeyPress(Key.Escape, RawInputModifiers.None, PhysicalKey.Escape, "Escape");
        window.KeyRelease(Key.Escape, RawInputModifiers.None, PhysicalKey.Escape, "Escape");
        await Find<TextBlock>("history-49.zip");
        Console.WriteLine("PASS 50 history entries, bounded page, off-page updates, search and removal.");
    }
}
