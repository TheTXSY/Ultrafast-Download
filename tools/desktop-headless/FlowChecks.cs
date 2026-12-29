using System.Text.Json.Nodes;
using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Controls.ApplicationLifetimes;
using Avalonia.Headless;
using Avalonia.Media.Imaging;
using Avalonia.Styling;
using Avalonia.VisualTree;
using Ufd.Desktop;

namespace Ufd.DesktopSmoke;

public sealed partial class SmokeApp
{
    private static async Task CheckFlow(IClassicDesktopStyleApplicationLifetime desktop, MainWindow window, string data, string fixture)
    {
        Task<T> Find<T>(string name) where T : Control => Until(() =>
            window.GetVisualDescendants().OfType<T>().FirstOrDefault(c => c.IsEffectivelyVisible &&
            (AutomationProperties.GetName(c) == name || c is Button b && Equals(b.Content,name))), name);
        async Task Press(string label) => await Click(window, await Find<Button>(label), false);
        async Task Shot(string name)
        {
            if (Environment.GetEnvironmentVariable("UFD_TEST_DASHBOARD_CAPTURES") is not { Length: > 0 } dest) return;
            await Task.Delay(450);
            using var shot = window.CaptureRenderedFrame()!;
            shot.Save(Path.Combine(dest, "flow8-" + name + ".png"), PngBitmapEncoderOptions.Default);
        }
        var pdf = MainWindow.PassagePdf(string.Concat(Enumerable.Repeat("演讲 · École · A long passage\n", 60)));
        Require(pdf.AsSpan().StartsWith("%PDF-"u8) && pdf.AsSpan().IndexOf("%%EOF"u8) >= 0, "Missing PDF envelope");
        await Press("我同意，开始使用");
        await Press("设置");
        await Press("外观与存储");
        await Click(window, await Find<CheckBox>("墨青深色模式"), false);
        await Until(() => window.ActualThemeVariant == ThemeVariant.Dark ? window : null, "dark theme");
        await Shot("appearance");
        await Press("下载");
        await Shot("home");
        var menu = (MenuFlyout)(await Find<Button>("批量操作")).Flyout!;
        var mini = menu.ItemsSource!.OfType<MenuItem>().First(i => Equals(i.Header,"迷你悬浮窗"));
        mini.RaiseEvent(new Avalonia.Interactivity.RoutedEventArgs(MenuItem.ClickEvent));
        var panel = await Until(() => desktop.Windows.FirstOrDefault(w => w.Topmost),"mini window");
        Require(panel.Width < 340 && !panel.ShowInTaskbar, "Mini window used full chrome");
        panel.Close();
        var page = JsonNode.Parse("""
            {"title":"Flow","assets":[
             {"kind":"video","url":"https://assets.invalid/film.mp4","title":"film.mp4"},
             {"kind":"file","url":"https://assets.invalid/notes.txt?token=private","title":"notes.txt"}
            ]}
            """);
        window.SetDiscovery(page, "https://assets.invalid/article");
        foreach (string name in new[]{"film.mp4","notes.txt"})
        {
            var item = await Find<CheckBox>(name);
            if (item.IsChecked != true) await Click(window, item, false);
        }
        await Press("加入素材篮");
        await Press("素材篮");
        await Press("工作空间");
        (await Find<TextBox>("项目名称")).Text = "演讲";
        (await Find<TextBox>("自定义文件名")).Text = "开场";
        await Press("保存所选");
        string dir = Path.Combine(data,"Workspaces");
        string file = await Until(() => Directory.Exists(dir) ? Directory.GetFiles(dir,"*.json").SingleOrDefault() : null,"workspace");
        var json = File.ReadAllText(file);
        Require(!json.Contains("private") && !json.Contains("notes.txt") && json.Contains("film.mp4"),"private link persisted");
        await Shot("workspace");
        await Press("从素材篮移除");
        await Press("工作空间");
        await Press("合并到素材篮");
        await Find<CheckBox>("film.mp4");
        Require(window.GetVisualDescendants().OfType<TextBox>().Any(c => c.Text == "开场"), "lost custom name");
        await Press("工作空间");
        await Press("合并到素材篮");
        Require(window.GetVisualDescendants().OfType<CheckBox>().Count(c => c.Classes.Contains("asset")) == 2, "duplicate merge");
        await Press("设置");
        await Click(window, await Find<CheckBox>("墨青深色模式"),false);
        await Until(() => window.ActualThemeVariant == ThemeVariant.Light ? window : null, "light theme");
        Console.WriteLine("PASS Flow theme change, mini window, private link omission, named save, merge and deduplication.");
        await Press("传输与安全");
        var disclose = await Until(() => window.GetVisualDescendants().OfType<Expander>()
            .FirstOrDefault(item => Equals(item.Header, "扫描器与会话权限") && item.IsEffectivelyVisible), "session settings");
        if (!disclose.IsExpanded) await Click(window, disclose, false);
        var local = await Find<CheckBox>("允许本次会话访问本地网络");
        await Click(window, local, false);
        Require(local.IsChecked == true, "The fixture needs local network access");
        var zip = new Uri(new Uri(fixture), "/flow.zip").AbsoluteUri;
        window.SetDiscovery(new JsonObject { ["title"]="Archive", ["assets"]=new JsonArray {
            new JsonObject { ["kind"]="file", ["title"]="flow.zip", ["url"]=zip } } }, fixture);
        await Find<CheckBox>("flow.zip");
        var options = window.GetVisualDescendants().OfType<Button>().Where(b => b.IsEffectivelyVisible)
            .Select(b => b.Flyout).OfType<MainWindow.MaterialMenu>().Single();
        options.Prepare();
        var browse = options.ItemsSource!.OfType<MenuItem>().Single(i => Equals(i.Header,"按需读取 ZIP"));
        browse.RaiseEvent(new Avalonia.Interactivity.RoutedEventArgs(MenuItem.ClickEvent));
        var picker = await Until(() => desktop.Windows.FirstOrDefault(w => w.Title?.Contains("按需读取 ZIP") == true),"archive dialog");
        var filter = await Until(() => picker.GetVisualDescendants().OfType<TextBox>()
            .FirstOrDefault(c => c.PlaceholderText == "搜索压缩包内的文件"), "archive search");
        try { await Until(() => filter.IsEnabled ? filter : null, "archive directory"); }
        catch (TimeoutException e)
        {
            throw new InvalidOperationException(string.Join(" / ", picker.GetVisualDescendants().OfType<TextBlock>()
                .Select(c => c.Text)), e);
        }
        filter.Text = "notes";
        await Until(() => picker.GetVisualDescendants().OfType<ComboBox>()
            .FirstOrDefault(c => Equals(c.SelectedItem, "book/flow-notes.txt")), "filtered entry");
        var save = picker.GetVisualDescendants().OfType<Button>().Single(b => AutomationProperties.GetName(b) == "下载所选");
        await Click(picker, save, false);
        await Until(() => File.Exists(Path.Combine(data,"Downloads","flow-notes.txt")) ? window : null, "saved archive member");
    }
}
