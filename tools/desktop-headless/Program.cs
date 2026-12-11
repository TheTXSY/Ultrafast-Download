using System.Diagnostics;
using System.Security.Cryptography;
using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Controls.ApplicationLifetimes;
using Avalonia.Headless;
using Avalonia.Input;
using Avalonia.Input.Platform;
using Avalonia.Interactivity;
using Avalonia.Media.Imaging;
using Avalonia.VisualTree;
using Ufd.Desktop;

namespace Ufd.DesktopSmoke;

internal static class Program
{
    [STAThread]
    public static int Main(string[] args) => args.Contains("--live-native")
        ? AppBuilder.Configure<SmokeApp>().UsePlatformDetect()
            .With(new Win32PlatformOptions { RenderingMode = [Win32RenderingMode.Software] })
            .StartWithClassicDesktopLifetime(args)
        : AppBuilder.Configure<SmokeApp>()
            .UseSkia()
            .UseHeadless(new AvaloniaHeadlessPlatformOptions { UseHeadlessDrawing = false })
            .StartWithClassicDesktopLifetime(args);
}

public sealed partial class SmokeApp : App
{
    public override void OnFrameworkInitializationCompleted()
    {
        base.OnFrameworkInitializationCompleted();
        if (ApplicationLifetime is not IClassicDesktopStyleApplicationLifetime { MainWindow: { } window } desktop)
            throw new InvalidOperationException("The offscreen desktop window could not start.");
        var args = desktop.Args ?? [];
        var fixture = args[Array.IndexOf(args, "--fixture-url") + 1];
        var data = args[Array.IndexOf(args, "--data-dir") + 1];
        if (args.Contains("--live-native"))
            CloakTestWindow(window);
        window.Opened += async (_, _) =>
        {
            try
            {
                if (args.Contains("--live-native"))
                    await CheckLiveNative(window, fixture, data, args.Contains("--live-stream"), args.Contains("--check-languages"));
                else if (args.Contains("--check-removed-job"))
                    await CheckRemovedJob(window, data);
                else if (args.Contains("--check-languages"))
                    await CheckLanguages(window, fixture, data, args.Contains("--check-language-restart"));
                else
                {
                    await Exercise(window, fixture, data);
                    if (args.Contains("--check-vsr-dialog"))
                        await CheckVsrDialog(desktop, window, data, args.Contains("--check-vsr-encode"));
                    if (args.Contains("--visual-browser"))
                        await CheckVisual(window, fixture, data, args);
                }
            }
            catch (Exception e)
            {
                Console.Error.WriteLine(e);
                desktop.Shutdown(1);
                return;
            }
            window.Close();
        };
    }

    private static async Task CheckLanguages(Window window, string fixture, string data, bool restarted)
    {
        Task<T> Find<T>(string name) where T : Control => Until(() =>
            window.GetVisualDescendants().OfType<T>().FirstOrDefault(control => control.IsEffectivelyVisible &&
                (AutomationProperties.GetName(control) == name || (control is TextBlock label && label.Text == name) ||
                    (control is Button button && Equals(button.Content, name)))), name);
        async Task Press(string name) => await Click(window, await Find<Button>(name), verifyPaint: false);
        if (restarted)
        {
            await Find<TextBlock>("Download workspace");
            await Find<TextBlock>("Completed");
            await Press("Settings");
            await Press("Appearance and storage");
            Require((await Find<Button>("English")).Classes.Contains("selected"), "English was not persisted.");
            Console.WriteLine("PASS restarted in English with the completed French-session download.");
            return;
        }

        await Press("English");
        await Find<TextBlock>("Usage policy v2");
        window.Width = 565;
        await Press("Français");
        await Find<TextBlock>("Conditions d’utilisation v2");
        Require(!window.FindControl<Border>("Island")!.IsVisible, "Selecting a language accepted the policy.");
        await ReadPolicy(window);
        await Press("J’accepte, ouvrir UFD");
        await Find<TextBlock>("Espace de téléchargement");
        await Find<TextBlock>("Activité réseau");
        await Press("Paramètres");
        var scanners = await Until(() => window.GetVisualDescendants().OfType<Expander>()
            .FirstOrDefault(item => Equals(item.Header, "Analyse antivirus et autorisations de session") &&
                item.IsEffectivelyVisible), "localized permissions");
        await Click(window, scanners, verifyPaint: false);
        await Click(window, await Find<CheckBox>("Autoriser l’accès au réseau local pour cette session"), verifyPaint: false);
        await Press("Transferts");
        var input = await Until(() => window.GetVisualDescendants().OfType<TextBox>()
            .FirstOrDefault(control => AutomationProperties.GetAutomationId(control) == "ufd-link"), "localized link input");
        Require(input.PlaceholderText == "Coller un lien de page, de partage ou de fichier", "French link prompt was missing.");
        input.Text = fixture;
        await Press("Rechercher les médias");
        await Find<TextBlock>("Sélection des médias");
        await Press("Audio");
        await Click(window, await Find<CheckBox>("theme.wav"), verifyPaint: false);
        await Press("Télécharger la sélection");
        await Press("Voir la file");
        await Find<TextBlock>("Terminé");
        await Press("Paramètres");
        await Press("Apparence et stockage");
        await Find<TextBlock>("Langue de l’interface");
        await Press("English");
        await Find<TextBlock>("Langue enregistrée. Elle s’appliquera au prochain démarrage d’UFD.");
        Console.WriteLine("PASS English and French policies, compact French UI, asset selection, download and language change.");
    }

    private static async Task CheckVisual(Window window, string fixture, string data, string[] args)
    {
        string Arg(string name) => args[Array.IndexOf(args, name) + 1];
        Task<T> Find<T>(string name) where T : Control => Until(() =>
            window.GetVisualDescendants().OfType<T>().FirstOrDefault(control => control.IsEffectivelyVisible &&
                (AutomationProperties.GetName(control) == name || (control is Button button && Equals(button.Content, name)) ||
                    (control is TextBlock label && label.Text == name))), name);
        async Task Button(string name) => await Click(window, await Find<Button>(name), verifyPaint: false);
        window.Width = 1080;
        window.Height = 860;
        await Button("设置");
        await Button("组件与连接");
        await Button("开始本机配对");
        await Find<Button>("复制配对码");
        string code = await window.Clipboard!.TryGetTextAsync() ?? "";
        Require(code.Length == 32, "Pairing did not provide a session code.");
        var browser = new ProcessStartInfo(Arg("--node"))
        {
            UseShellExecute = false,
            CreateNoWindow = true,
            RedirectStandardInput = true
        };
        foreach (var value in new[] { Arg("--smoke-extension"), Arg("--visual-browser"), Arg("--extension"),
            Path.GetDirectoryName(data)!, new Uri(new Uri(fixture), "visual.html").AbsoluteUri, "--visual" })
            browser.ArgumentList.Add(value);
        using var run = Process.Start(browser) ?? throw new InvalidOperationException("Browser smoke process did not start.");
        await run.StandardInput.WriteLineAsync(code);
        run.StandardInput.Close();
        try { await run.WaitForExitAsync().WaitAsync(TimeSpan.FromSeconds(35)); }
        finally { if (!run.HasExited) run.Kill(entireProcessTree: true); }
        Require(run.ExitCode == 0, "Chrome visual selection failed.");

        var surface = await Find<Control>("网页框选画面");
        await Find<Button>("完整视频");
        var audio = await Find<Button>("原声");
        await Find<Button>("截取片段");
        Require(audio.Classes.Contains("selected"), "The chosen video format did not cross the bridge.");
        Require((await Find<Button>("保存框内画面")).IsEnabled, "A box over a canvas did not provide a crop.");
        using var png = new MemoryStream();
        surface.GetType().GetMethod("SaveCrop")!.Invoke(surface, [png]);
        png.Position = 0;
        using var image = new Bitmap(png);
        Require(image.PixelSize.Width > 50 && image.PixelSize.Width < 400 && image.PixelSize.Height > 30,
            "The blank area crop did not match the drawn rectangle.");
        if (Environment.GetEnvironmentVariable("UFD_TEST_VISUAL_CAPTURES") is { Length: > 0 } directory)
        {
            using var screenshot = window.CaptureRenderedFrame() ?? throw new InvalidOperationException("Missing picker frame.");
            screenshot.Save(Path.Combine(directory, "materials-visual.png"), PngBitmapEncoderOptions.Default);
        }
        await Button("素材列表");
        async Task<CheckBox> Material(string name) => await Find<CheckBox>(name);
        foreach (var name in new[] { "Dynamic episode", "Background", "Responsive", "Nested file" })
            Require((await Material(name)).IsChecked == true, "The box did not select " + name);
        var outside = await Material("outside.pdf");
        Require(outside.IsChecked == false, "The browser selected a file outside the boxes.");
        var episode = await Material("Dynamic episode");
        var background = await Material("Background");
        episode.BringIntoView();
        await Task.Delay(150);
        double RowY(Control row) => row.TranslatePoint(default, window)!.Value.Y;
        double originalY = RowY(background);
        await Click(window, episode, verifyPaint: false);
        Require(episode.IsChecked != true && Math.Abs(RowY(background) - originalY) < 1,
            "Unchecking the only selected video moved the rows beneath it.");
        await Click(window, episode, verifyPaint: false);
        Require(episode.IsChecked == true && Math.Abs(RowY(background) - originalY) < 1,
            "Checking a video moved the rows beneath it.");
        await Button("网页预览");
        surface.BringIntoView();
        await Task.Delay(450);
        Point Position(double x, double y) => surface.TranslatePoint(new Point(surface.Bounds.Width*x, surface.Bounds.Height*y), window)!.Value;
        var end = Position(.88, .22);
        var start = Position(.58, .08);
        window.MouseDown(end, MouseButton.Left);
        window.MouseMove(start);
        window.MouseUp(start, MouseButton.Left);
        await Button("素材列表");
        Require((await Material("outside.pdf")).IsChecked == true, "A reverse desktop drag did not update the list.");
        async Task FindMore()
        {
            var more = await Find<Button>("网页选项");
            var menu = (MenuFlyout)more.Flyout!;
            var item = menu.ItemsSource!.Cast<MenuItem>().Single(entry => Equals(entry.Header, "查找更多素材"));
            item.RaiseEvent(new RoutedEventArgs(MenuItem.ClickEvent));
        }
        await FindMore();
        Require((await Material("native-only.mp4")).IsChecked == false, "New native media should be available without being preselected.");
        Require((await Material("Dynamic episode")).IsChecked == true && (await Material("outside.pdf")).IsChecked == true,
            "Looking for more formats cleared the existing browser selection.");
        Require((await Find<Button>("原声")).Classes.Contains("selected"), "Looking for more formats lost the selected audio option.");
        await FindMore();
        await Find<TextBlock>("暂无更多素材，可在原网页用 UFD 扩展继续框选。");
        await Button("网页预览");
        await Find<Control>("网页框选画面");
        Require((await Find<Button>("保存框内画面")).IsEnabled, "Looking for more formats lost the viewport crop.");
        await Button("截取片段");
        await Button("下载所选");
        await Find<Button>("保存片段");
        await Until(() => File.Exists(Path.Combine(data, "Downloads", "outside.pdf")) ? new object() : null,
            "an ordinary file queued alongside a clip");
        Console.WriteLine("PASS browser and desktop boxes, native format fallback, deduplication, crop export and preserved media choices.");
    }

    private static async Task Exercise(Window window, string fixture, string data)
    {
        Task<T> Find<T>(string name) where T : Control => Until(() =>
            window.GetVisualDescendants().OfType<T>().FirstOrDefault(control => control.IsEffectivelyVisible &&
                (AutomationProperties.GetName(control) == name || (control is TextBlock label && label.Text == name) ||
                    (control is Button button && Equals(button.Content, name)))), name);
        async Task Button(string name) => await Click(window, await Find<Button>(name), verifyPaint: false);
        Control Readout(string id) => window.GetVisualDescendants().OfType<Control>()
            .Single(control => AutomationProperties.GetAutomationId(control) == id);
        string Meter(string id) => ((TextBlock)Readout(id)).Text ?? "";
        async Task CaptureDashboard(string name, bool compact = false)
        {
            if (Environment.GetEnvironmentVariable("UFD_TEST_DASHBOARD_CAPTURES") is not { Length: > 0 } directory)
                return;
            window.FindControl<ScrollViewer>("Scroll")!.Offset = default;
            if (compact)
                Readout("ufd-network-trend").GetVisualAncestors().OfType<Border>()
                    .First(card => AutomationProperties.GetName(card) == "网络状况").BringIntoView();
            await Task.Delay(100);
            using var image = window.CaptureRenderedFrame() ?? throw new InvalidOperationException("No dashboard frame.");
            image.Save(Path.Combine(directory, name + ".png"), PngBitmapEncoderOptions.Default);
        }

        await ReadPolicy(window);
        await Button("我同意，开始使用");
        await Find<TextBlock>("网络状况");
        Require(Meter("ufd-speed") == "0 B/s" && Meter("ufd-network-peak") == "0 B/s" &&
            Meter("ufd-network-downloads") == "0 项", "The dashboard did not start idle.");
        await Button("环境检测");
        await Until(() => window.GetVisualDescendants().OfType<TextBlock>().FirstOrDefault(text =>
            AutomationProperties.GetAutomationId(text) == "ufd-environment-report" &&
            text.IsEffectivelyVisible && text.Text?.Contains("近期已学习线路") == true), "environment report");
        await Button("设置");
        await Click(window, await Find<Button>("外观与存储"));
        var reduced = await Find<CheckBox>("减少动态效果");
        await Click(window, reduced);
        Require(reduced.IsChecked == true, "The settings row did not toggle.");
        await Button("传输与安全");
        await Button("UltraFast");
        var config = Path.Combine(data, "settings.toml");
        await Until(() => File.Exists(config) && File.ReadAllText(config).Contains("performance = \"ultra-fast\"")
            ? new object() : null, "persisted UltraFast profile");
        var disclose = await Until(() => window.GetVisualDescendants().OfType<Expander>()
            .FirstOrDefault(item => Equals(item.Header, "扫描器与会话权限") && item.IsEffectivelyVisible), "scanner preferences");
        // The disclosure starts collapsed. Its header is the entire visible control.
        await Click(window, disclose, verifyPaint: false);
        var local = await Find<CheckBox>("允许本次会话访问本地网络");
        await Click(window, local);
        Require(local.IsChecked == true, "The session permission row did not toggle.");

        await Button("下载");
        var input = await Until(() => window.GetVisualDescendants().OfType<TextBox>()
            .FirstOrDefault(control => AutomationProperties.GetAutomationId(control) == "ufd-link"), "link input");
        input.Text = fixture;
        await Button("识别链接");
        await Find<CheckBox>("notes.txt");
        await Click(window, await Find<Button>("音频"));
        var song = await Find<CheckBox>("theme.wav");
        Require(!window.GetVisualDescendants().OfType<CheckBox>().Any(c => AutomationProperties.GetName(c) == "notes.txt"),
            "The audio filter left a non-audio file visible.");
        await Click(window, song);
        Require(song.IsChecked == true, "Clicking the right edge of the material did not select it.");
        var menu = (MenuFlyout)(await Find<Button>("网页选项")).Flyout!;
        menu.ItemsSource!.Cast<MenuItem>().Single(item => Equals(item.Header, "更新素材链接"))
            .RaiseEvent(new RoutedEventArgs(MenuItem.ClickEvent));
        var refreshed = await Until(() => window.GetVisualDescendants().OfType<CheckBox>()
            .FirstOrDefault(item => item.IsEffectivelyVisible && item != song && AutomationProperties.GetName(item) == "theme.wav"),
            "refreshed audio row");
        Require(refreshed.IsChecked == true, "Refreshing the same webpage cleared its selection.");
        await Button("全部");
        Require((await Find<CheckBox>("theme.wav")).IsChecked == true, "Switching filters lost the user's selection.");
        await Button("下载所选");
        await Button("查看队列");
        await Find<TextBlock>("已完成");
        var files = Directory.GetFiles(Path.Combine(data, "Downloads"));
        Require(files.Length == 1 && Path.GetFileName(files[0]) == "theme.wav", "The queue downloaded the wrong items.");
        await Click(window, await Find<Button>("待确认"));
        await Find<TextBlock>("当前没有待确认的文件");

        await Button("全部");
        input.Text = new Uri(new Uri(fixture), "slow.bin").AbsoluteUri;
        await Button("直接下载");
        await Until(() => Meter("ufd-speed") != "0 B/s" && Meter("ufd-network-peak") != "0 B/s" &&
            Meter("ufd-network-downloads") == "1 项" ? new object() : null, "live network readouts");
        var chart = Readout("ufd-network-trend");
        Require(chart.Bounds.Width > 300 && chart.Bounds.Height >= 70, "The wide network chart lost its plot area.");
        await CaptureDashboard("network-wide");
        await Until(() => window.GetVisualDescendants().OfType<TextBlock>()
            .FirstOrDefault(text => text.IsEffectivelyVisible && text.Text?.StartsWith("预计剩余 ") == true),
            "a real download ETA");
        await Until(() => File.Exists(Path.Combine(data, "Downloads", "slow.bin")) ? new object() : null,
            "throttled download completion");
        await Until(() => Meter("ufd-speed") == "0 B/s" && Meter("ufd-network-downloads") == "0 项"
            ? new object() : null, "network dashboard returning to idle");
        Require(Meter("ufd-network-peak") != "0 B/s", "The dashboard lost the recent peak when the download finished.");

        await RemoveDownloadRow(window, await Find<TextBlock>("slow.bin"));
        Require(File.Exists(Path.Combine(data, "Downloads", "slow.bin")), "Removing a row deleted its file.");
        await Button("直接下载");
        await RemoveDownloadRow(window, await Find<TextBlock>("slow.bin"));
        Require(Directory.GetFiles(Path.Combine(data, "Downloads")).Length == 2, "Re-adding a removed job duplicated its file.");

        window.Width = 500;
        window.Height = 520;
        await Until(() => chart.Bounds.Width > 295 && chart.Bounds.Width < 455
            && chart.TranslatePoint(default, window)?.Y > Readout("ufd-speed").TranslatePoint(default, window)?.Y
            ? new object() : null, "stacked compact network plot");
        await CaptureDashboard("network-compact", compact: true);
        await Button("素材");
        await Find<Button>("下载所选");
        Require(window.ClientSize.Width < 600, "The compact layout was not exercised.");
        Console.WriteLine("PASS the network dashboard used real download rates, kept the recent peak and stacked at compact width.");
        Console.WriteLine("PASS offscreen Skia frames, UltraFast settings, download queue, ETA, removal and re-adding, and compact layout.");
    }

    private static async Task RemoveDownloadRow(Window window, TextBlock title)
    {
        var row = title.GetVisualAncestors().OfType<Border>().First(card => card.Classes.Contains("card"));
        var remove = await Until(() => row.GetVisualDescendants().OfType<Button>()
            .FirstOrDefault(button => button.IsEffectivelyVisible && AutomationProperties.GetName(button) == "从列表移除"),
            "remove download button");
        await Click(window, remove, verifyPaint: false);
        await Until(() => !window.GetVisualDescendants().Contains(title) ? new object() : null,
            "removed download row");
    }

    private static async Task CheckRemovedJob(Window window, string data)
    {
        var rows = () => window.GetVisualDescendants().OfType<TextBlock>().Where(text => text.IsEffectivelyVisible);
        await Until(() => rows().FirstOrDefault(text => text.Text == "theme.wav"), "restored existing download");
        Require(!rows().Any(text => text.Text == "slow.bin"), "The removed job returned after restarting UFD.");
        Require(File.Exists(Path.Combine(data, "Downloads", "slow.bin")), "The downloaded file was lost after restart.");
        Console.WriteLine("PASS download-list removal persists across restart and preserves the output file.");
    }

    private static async Task CheckVsrDialog(IClassicDesktopStyleApplicationLifetime desktop, Window window, string data, bool encode)
    {
        window.Width = 1110;
        window.Height = 758;
        Task<T> Find<T>(Window root, string name) where T : Control => Until(() =>
            root.GetVisualDescendants().OfType<T>().FirstOrDefault(c => c.IsEffectivelyVisible &&
                (AutomationProperties.GetName(c) == name || c is Button b && Equals(b.Content, name))), name);
        await Click(window, await Find<Button>(window, "设置"), verifyPaint: false);
        await Click(window, await Find<Button>(window, "高级设置"), verifyPaint: false);
        (await Find<ComboBox>(window, "RTX 模型")).SelectedIndex = 1;
        (await Find<ComboBox>(window, "编码画质")).SelectedIndex = 1;
        (await Find<ComboBox>(window, "处理速度")).SelectedIndex = 2;
        await Click(window, await Find<Button>(window, "保存 RTX 默认值"), verifyPaint: false);
        var config = Path.Combine(data, "settings.toml");
        await Until(() => File.Exists(config) && File.ReadAllText(config).Contains("model = \"quality3\"") ? new object() : null,
            "persisted RTX defaults");
        await Click(window, await Find<Button>(window, "素材"), verifyPaint: false);
        await Click(window, await Find<Button>(window, "视频"), verifyPaint: false);
        var material = await Find<CheckBox>(window, "fixture.mp4");
        if (encode)
        {
            async Task CheckOpeningPreview(CheckBox asset, bool partial)
            {
                var preview = asset.GetVisualAncestors().OfType<Grid>().SelectMany(grid => grid.Children.OfType<Button>())
                    .First(button => AutomationProperties.GetName(button) == "预览");
                await Click(window, preview, verifyPaint: false);
                var player = await Until(() => desktop.Windows.FirstOrDefault(w => w.Title == "视频预览"), "material preview window");
                var image = await Find<Image>(player, "预览画面");
                await Until(() => image.Source is not null ? new object() : null, "decoded material frame");
                var position = player.GetVisualDescendants().OfType<NumericUpDown>().Single();
                Require(position.IsVisible == !partial, "The material preview showed the wrong seek controls.");
                await Click(player, await Find<Button>(player, "关闭预览"), verifyPaint: false);
            }
            await CheckOpeningPreview(material, partial: false);
            await CheckOpeningPreview(await Find<CheckBox>(window, "long-preview.mp4"), partial: true);
            await CheckOpeningPreview(await Find<CheckBox>(window, "opening.m3u8"), partial: true);
            Console.WriteLine("PASS direct offscreen previews of a short video, a bounded long video and HLS.");
        }
        await Click(window, material, verifyPaint: false);
        await Click(window, await Find<Button>(window, "下载所选"), verifyPaint: false);
        await Click(window, await Find<Button>(window, "查看队列"), verifyPaint: false);
        await Click(window, await Find<Button>(window, "RTX 超分"), verifyPaint: false);
        var dialog = await Until(() => desktop.Windows.FirstOrDefault(w => w.Title == "NVIDIA RTX 超分辨率"),
            "NVIDIA choices");
        var model = await Find<ComboBox>(dialog, "RTX 模型");
        var quality = await Find<ComboBox>(dialog, "编码画质");
        var mode = await Find<ComboBox>(dialog, "处理速度");
        Require(model.SelectedIndex == 1 && quality.SelectedIndex == 1 && mode.SelectedIndex == 2,
            "The RTX dialog did not load the saved defaults.");
        for (int i = 0; i < 3; i++)
        {
            mode.SelectedIndex = i;
            Require(model.SelectedIndex == 1 && quality.SelectedIndex == 1, "Changing speed altered the selected quality.");
        }
        var scale = await Find<ComboBox>(dialog, "输出尺寸");
        scale.SelectedIndex = 3;
        await Find<NumericUpDown>(dialog, "目标宽度");
        await Find<NumericUpDown>(dialog, "目标高度");
        if (encode)
        {
            scale.SelectedIndex = 0;
            mode.SelectedIndex = 0;
            await Click(dialog, await Find<Button>(dialog, "开始超分"), verifyPaint: false);
            var output = Path.Combine(data, "Downloads", "fixture-NVIDIA超分.mkv");
            await Until(() => File.Exists(output) ? new object() : null, "encoded RTX output", timeoutSeconds: 45);
            var title = await Until(() => window.GetVisualDescendants().OfType<TextBlock>()
                .FirstOrDefault(control => control.Text == Path.GetFileName(output) && control.IsEffectivelyVisible), "RTX queue entry");
            var row = title.GetVisualAncestors().OfType<Border>().First(card => card.Classes.Contains("card"));
            var preview = await Until(() => row.GetVisualDescendants().OfType<Button>()
                .FirstOrDefault(button => AutomationProperties.GetName(button) == "预览" && button.IsEffectivelyVisible), "RTX preview action");
            await Click(window, preview, verifyPaint: false);
            var comparison = await Until(() => desktop.Windows.FirstOrDefault(w => w.Title == "视频预览"), "preview window");
            var original = await Find<Image>(comparison, "原片画面");
            var current = await Find<Image>(comparison, "预览画面");
            await Until(() => original.Source is not null && current.Source is not null ? new object() : null, "decoded comparison frames");
            var position = await Find<NumericUpDown>(comparison, "预览时间（秒）");
            Require(position.Maximum > 0, "The preview did not expose its duration.");
            position.Value = Math.Min(.1m, position.Maximum);
            var previous = current.Source;
            await Click(comparison, await Find<Button>(comparison, "查看此帧"), verifyPaint: false);
            await Until(() => current.Source != previous ? new object() : null, "preview after seeking");
            await Click(comparison, await Find<Button>(comparison, "关闭预览"), verifyPaint: false);
            Console.WriteLine("PASS offscreen synchronized source/output frame preview and seeking.");
        }
        else
        {
            await Click(dialog, await Find<Button>(dialog, "取消"), verifyPaint: false);
        }
        Require(File.Exists(Path.Combine(data, "Downloads", "fixture.mp4")), "The original video was not preserved.");
        Console.WriteLine(encode ? "PASS offscreen RTX submission and MKV output." :
            "PASS offscreen RTX defaults, independent size/speed/model/quality selectors, and cancel.");
    }

    private static async Task ReadPolicy(Window window, bool native = false)
    {
        Button? Find(string id) => window.GetVisualDescendants().OfType<Button>()
            .FirstOrDefault(button => button.IsEffectivelyVisible && button.IsEnabled &&
                AutomationProperties.GetAutomationId(button) == id);
        Require(Find("ufd-policy-accept") == null, "The policy could be accepted before reading.");
        for (int i = 0; i < 5; i++)
        {
            var next = await Until(() => Find("ufd-policy-next"), "next written usage term");
            if (native)
                next.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            else
                await Click(window, next, verifyPaint: false);
            Require(i == 4 || Find("ufd-policy-accept") == null, "Acceptance appeared before the final clause.");
        }
        await Until(() => Find("ufd-policy-accept"), "accept the complete policy");
    }

    private static async Task Click(Window window, Control target, bool verifyPaint = true)
    {
        target.BringIntoView();
        await Task.Delay(420);
        var edge = target.TranslatePoint(new Point(target.Bounds.Width - 4, target.Bounds.Height / 2), window)
            ?? throw new InvalidOperationException("The click target is not attached to the window.");
        Require(new Rect(window.ClientSize).Contains(edge), $"The click target is clipped: {AutomationProperties.GetName(target)}.");
        window.MouseMove(new Point(10, 80));
        await Task.Delay(180);
        var idle = verifyPaint ? Frame(window) : "";
        window.MouseMove(edge);
        await Task.Delay(180);
        var hover = verifyPaint ? Frame(window) : "";
        window.MouseDown(edge, MouseButton.Left);
        await Task.Delay(180);
        var pressed = verifyPaint ? Frame(window) : "";
        window.MouseUp(edge, MouseButton.Left);
        if (verifyPaint)
            Require(idle != hover && hover != pressed, $"Missing pixel feedback at {AutomationProperties.GetName(target)}.");
    }

    private static string Frame(Window window)
    {
        using var image = window.CaptureRenderedFrame() ?? throw new InvalidOperationException("No Skia frame was rendered.");
        using var stream = new MemoryStream();
        image.Save(stream, PngBitmapEncoderOptions.Default);
        return Convert.ToHexString(SHA256.HashData(stream.GetBuffer().AsSpan(0, (int)stream.Length)));
    }

    private static async Task<T> Until<T>(Func<T?> lookup, string description, int timeoutSeconds = 12) where T : class
    {
        var timer = Stopwatch.StartNew();
        do
        {
            if (lookup() is { } value)
                return value;
            await Task.Delay(30);
        } while (timer.Elapsed < TimeSpan.FromSeconds(timeoutSeconds));
        throw new TimeoutException($"Timed out waiting for {description}.");
    }

    private static void Require(bool condition, string message)
    {
        if (!condition)
            throw new InvalidOperationException(message);
    }
}
