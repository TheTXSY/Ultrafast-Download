using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text.Json.Nodes;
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
using static Ufd.Desktop.Localization;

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
                if (args.Contains("--patch-locale"))
                {
                    await CheckPatchLocale(window, args[Array.IndexOf(args,"--patch-locale") + 1]);
                    window.Close();
                    return;
                }
                if (args.Contains("--check-policy-decline"))
                {
                    await CheckPolicyDecline(window, data);
                    return;
                }
                if (args.Contains("--flow"))
                    await CheckFlow(desktop,(MainWindow)window,data,fixture);
                else if (args.Contains("--footprint"))
                    await Footprint(window,fixture);
                else if (args.Contains("--review"))
                    await CheckReview(window,fixture,data);
                else if (args.Contains("--check-install"))
                    await CheckInstall(window, data);
                else if (args.Contains("--focus-assets"))
                    await CheckAssetEditor(window, fixture, data);
                else if (args.Contains("--in-focus"))
                    await CheckFocus(desktop, window, fixture, data);
                else if (args.Contains("--live-native"))
                    await CheckLiveNative(window, fixture, data, args.Contains("--live-stream"), args.Contains("--check-languages"), args.Contains("--web-reopen"));
                else if (args.Contains("--check-removed-job"))
                    await CheckRemovedJob(window, data);
                else if (args.Contains("--check-languages"))
                    await CheckLanguages(window, fixture, data, args.Contains("--check-language-restart"));
                else
                {
                    CheckMeters();
                    await Exercise(window, fixture, data);
                    await CheckComparison();
                    if (args.Contains("--check-vsr-dialog"))
                        await CheckVsrDialog(desktop, window, data, args.Contains("--check-vsr-encode"), args.Contains("--check-previews"));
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

    private static async Task PolicyFrame(Window window, string name)
    {
        await Task.Delay(300);
        if (Environment.GetEnvironmentVariable("UFD_TEST_POLICY_CAPTURES") is not { Length: > 0 } directory)
            return;
        using var image = window.CaptureRenderedFrame() ?? throw new InvalidOperationException("Missing policy frame.");
        image.Save(Path.Combine(directory, name + ".png"), PngBitmapEncoderOptions.Default);
    }

    private static async Task CheckPolicyDecline(Window window, string data)
    {
        Task<T> Find<T>(string name) where T : Control => Until(() =>
            window.GetVisualDescendants().OfType<T>().FirstOrDefault(c => c.IsEffectivelyVisible &&
                (AutomationProperties.GetName(c) == name || c is TextBlock label && label.Text == name)), name);
        async Task Press(string name) => await Click(window, await Find<Button>(name), verifyPaint: false);
        await Find<TextBlock>("责任限制与法定权利");
        await PolicyFrame(window, "zh-first");
        Require(!window.GetVisualDescendants().OfType<CheckBox>().Any(c => c.IsChecked == true),
            "Optional services were preselected.");
        await Press("复制全文");
        string full = await window.Clipboard!.TryGetTextAsync() ?? "";
        Require(full.StartsWith("# UFD 使用政策 v4") && full.Contains("### 15. 确认、更新与退出"),
            "Copying the summary did not provide the complete policy.");
        await Press("查看第 10、11 条");
        var section = await Find<TextBlock>("10. 服务范围与责任限制");
        await PolicyFrame(window, "zh-liability");
        Require(section.TranslatePoint(default, window) is { Y: > 0 and < 280 }, "The limits shortcut missed section 10.");
        await Find<TextBlock>("11. 保留的权利与争议处理");
        await Press("返回摘要");
        await Press("地区条款");
        var canada = await Find<TextBlock>("12. 加拿大与魁北克");
        await PolicyFrame(window, "zh-region");
        Require(canada.TranslatePoint(default, window) is { Y: > 0 and < 280 }, "The regional shortcut missed Canada.");
        await Find<TextBlock>("13. 美国");
        await Press("返回摘要");
        window.Width = 460;
        window.Height = 480;
        await PolicyFrame(window, "zh-compact");
        await Press("详细条款");
        await Find<TextBlock>("01. 适用范围与软件许可");
        await Press("返回摘要");
        Require(!File.Exists(Path.Combine(data, "consent.json")), "Reading the policy wrote a receipt.");
        await Press("不同意并退出");
        Console.WriteLine("PASS summary, copy, liability, regional terms, compact view and decline.");
    }

    private static async Task CheckPatchLocale(Window window, string locale)
    {
        await Until(() => Language == locale && window.GetVisualDescendants().OfType<TextBlock>()
            .Any(b => b.Text == T("下载工作台")) ? window : null, "stored locale and dashboard " + locale);
        Require(T("插件") == (locale switch { "de" => "Erweiterungen", "es" => "Complementos",
            "ja" => "プラグイン", "zh-TW" => "外掛", _ => "" }), "Language fallback used in place of translation.");
        Task<Button> Find(string title) => Until(() => window.GetVisualDescendants().OfType<Button>()
            .FirstOrDefault(b => b.IsEffectivelyVisible && b.IsEffectivelyEnabled &&
                AutomationProperties.GetName(b) == T(title)), title);
        await Click(window, await Find("插件"),verifyPaint:false);
        await Click(window, await Find("语言包"),verifyPaint:false);
        foreach (int width in new[] { 590, 820, 1160 })
        {
            window.Width = width;
            await Task.Delay(320);
            foreach (string title in new[]{"网页过滤","网站适配","语言包","程序更新","识别扩展"})
            {
                var b=await Find(title);
                var edge=b.TranslatePoint(new Point(b.Bounds.Width-2,1),window);
                Require(edge is { } p && new Rect(window.ClientSize).Contains(p), "Clipped: " + T(title));
            }
            if (Environment.GetEnvironmentVariable("UFD_TEST_DASHBOARD_CAPTURES") is { Length: > 0 } directory)
            {
                using var image = window.CaptureRenderedFrame() ?? throw new InvalidOperationException("Missing patch frame.");
                image.Save(Path.Combine(directory,$"locale-{locale}-{width}.png"),PngBitmapEncoderOptions.Default);
            }
        }
        Console.WriteLine($"PASS installed {locale}, restart, navigation and responsive patch controls");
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
            await Press("Usage policy");
            await Find<TextBlock>("Liability limits and your rights");
            await Press("Full terms");
            await Find<TextBlock>("13. United States");
            Require(!window.GetVisualDescendants().OfType<Button>().Any(b =>
                Equals(b.Content, "I agree, start using UFD")), "Read-only policy asked for consent.");
            await PolicyFrame(window, "en-settings");
            await Press("Appearance and storage");
            Require((await Find<Button>("English")).Classes.Contains("selected"), "English was not persisted.");
            Console.WriteLine("PASS restarted in English with the completed French-session download.");
            return;
        }

        var receipt = Path.Combine(data, "consent.json");
        var oldReceipt = File.ReadAllBytes(receipt);
        await Find<TextBlock>("政策已更新或原记录已失效，请重新确认。");
        await PolicyFrame(window, "zh-update");
        await Press("English");
        await Find<TextBlock>("Usage policy v4");
        await Find<TextBlock>("Liability limits and your rights");
        await PolicyFrame(window, "en-summary");
        await Press("Full terms");
        await Find<TextBlock>("10. Service scope and limits on liability");
        window.Width = 565;
        await Press("Français");
        await Find<TextBlock>("Conditions d’utilisation v4");
        await Find<TextBlock>("12. Canada et Québec");
        await PolicyFrame(window, "fr-full");
        await Press("Résumé");
        await Find<TextBlock>("Limites de responsabilité et droits");
        await PolicyFrame(window, "fr-summary");
        window.Width = 1110;
        await PolicyFrame(window, "fr-wide");
        window.Width = 460;
        await PolicyFrame(window, "fr-small");
        await Press("Par région");
        await Find<TextBlock>("12. Canada et Québec");
        await Press("Retour au résumé");
        Require(!window.FindControl<Border>("Island")!.IsVisible, "Selecting a language accepted the policy.");
        Require(oldReceipt.SequenceEqual(File.ReadAllBytes(receipt)), "Changing language modified a prior receipt.");
        await Press("J’accepte, ouvrir UFD");
        await Find<TextBlock>("Espace de téléchargement");
        window.Width = 565;
        Require(JsonNode.Parse(File.ReadAllText(receipt))?["version"]?.ToString() == "4", "Did not accept policy v4.");
        CheckArchiveFeedback();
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
        await Press("Tout");
        await CheckSelectionTray(window, await Find<Button>("Télécharger la sélection"));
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
        // Parallel downloads finish independently. Closing the whole desktop as
        // soon as outside.pdf arrives can cancel the nested file mid-scan.
        await Until(() => Directory.EnumerateFiles(Path.Combine(data, "Downloads"))
            .Any(f => new FileInfo(f).Length == "A file selected inside the nested document.\n"u8.Length &&
                File.ReadAllText(f) == "A file selected inside the nested document.\n") ? window : null,
            "delivery of the nested file alongside the clip", 25);
        Console.WriteLine("PASS browser and desktop boxes, native format fallback, deduplication, crop export and preserved media choices.");
    }

    private static async Task CheckNavigationMotion(Window window)
    {
        var nav = window.FindControl<StackPanel>("NavBar")!;
        var lens = window.FindControl<Border>("Lens")!;
        var ink = window.FindControl<StackPanel>("NavInk")!;
        var page = window.FindControl<ContentControl>("PageHost")!;
        var translation = (Avalonia.Media.TranslateTransform)lens.RenderTransform!;
        double first = (window.FindControl<Border>("Island")!.Height - lens.Height) / 2;
        double tab = nav.Children[0].Bounds.Width;
        void Select(int index) => ((Button)nav.Children[index]).RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
        void CheckInk() => Require(!ink.IsHitTestVisible && ink.Clip is Avalonia.Media.RectangleGeometry clip &&
            Math.Abs(clip.Rect.X - translation.X) < .01 && Math.Abs(clip.Rect.Width - lens.Width) < .01 &&
            clip.Rect.Y == first && clip.RadiusX * 2 == lens.Height,
            "The high-contrast ink did not move with the navigation lens.");
        Select(2);
        if (!window.Classes.Contains("motion"))
            Require(Math.Abs(translation.X - (first + 2 * tab)) < .01 && page.Opacity == 1,
                "Reduced-motion navigation did not immediately present the destination.");
        if (window.Classes.Contains("motion"))
        {
            await Until(() =>
            {
                AvaloniaHeadlessPlatform.ForceRenderTimerTick(1);
                return translation.X > first && translation.X < first + tab * 2 ? lens : null;
            }, "an intermediate frame of the moving navigation pill");
            CheckInk();
            double mid = translation.X;
            Select(0);
            Require(Math.Abs(translation.X - mid) < .01, "Reversing navigation jumped to a tab boundary.");
        }
        Select(1);
        Select(0);
        await Until(() =>
        {
            AvaloniaHeadlessPlatform.ForceRenderTimerTick(1);
            return Math.Abs(translation.X - first) < .01 && Math.Abs(page.Opacity - 1) < .001 &&
                Math.Abs(lens.Width - (tab - 12)) < .01 ? lens : null;
        }, "settled navigation after rapid reversals");
        CheckInk();
        Console.WriteLine("PASS navigation reversals and final page position.");
    }

    private static async Task CheckScaledNavigation(Window window)
    {
        var nav = window.FindControl<StackPanel>("NavBar")!;
        var ink = window.FindControl<StackPanel>("NavInk")!;
        var lens = window.FindControl<Border>("Lens")!;
        var original = window.ClientSize;
        double originalScale = window.RenderScaling;
        ((Button)nav.Children[4]).RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
        foreach (double scale in new[] { 1.25, 1.5, 1.75, 2 })
        {
            window.SetRenderScaling(scale);
            window.Width = 645;
            await Until(() =>
            {
                AvaloniaHeadlessPlatform.ForceRenderTimerTick(1);
                if (Math.Abs(window.ClientSize.Width - 645) > 1)
                    return null;
                var last = nav.Children[4];
                var center = lens.TranslatePoint(new Point(lens.Bounds.Width / 2, lens.Bounds.Height / 2), last);
                if (center == null || Math.Abs(center.Value.X - last.Bounds.Width / 2) * scale > 1)
                    return null;
                for (int i = 0; i < nav.Children.Count; i++)
                {
                    var button = (Button)nav.Children[i];
                    var copy = ink.Children[i].GetVisualDescendants().OfType<StackPanel>().First();
                    var gap = copy.TranslatePoint(default, (Control)button.Content!)!.Value;
                    if (Math.Abs(gap.X) * scale > .5 || Math.Abs(gap.Y) * scale > .5)
                        return null;
                    foreach (double x in new[] { 2.5, button.Bounds.Width - 2.5 })
                    {
                        var point = button.TranslatePoint(new Point(x, button.Bounds.Height / 2), window)!.Value;
                        if (window.InputHitTest(point) is not Visual hit || !hit.GetSelfAndVisualAncestors().Contains(button))
                            return null;
                    }
                }
                return nav;
            }, $"aligned navigation and both clickable edges at {scale:P0}");
        }
        window.SetRenderScaling(originalScale);
        window.Width = original.Width;
        window.Height = original.Height;
        ((Button)nav.Children[0]).RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
        await Until(() => window.ClientSize == original && lens.TranslatePoint(default, nav)?.X == 6 ? nav : null,
            "original scale and home tab after DPI changes");
        Console.WriteLine("PASS navigation ink, hit targets and fifth-tab alignment at 125%, 150%, 175% and 200%.");
    }

    private static async Task CheckNoticeMotion(Window window)
    {
        var host = window.FindControl<NoticeSlot>("NoticeHost")!;
        var notice = window.FindControl<Border>("Notice")!;
        var close = window.FindControl<Button>("Dismiss")!;
        var inspect = window.GetVisualDescendants().OfType<Button>().Single(b => AutomationProperties.GetName(b) == "识别链接");
        var scroll = window.FindControl<ScrollViewer>("Scroll")!;
        double top = scroll.Bounds.Y;
        void Press(Button target) => target.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
        Task<NoticeSlot> FrameAt(Func<bool> reached, string state) => Until(() =>
        {
            AvaloniaHeadlessPlatform.ForceRenderTimerTick(1);
            window.UpdateLayout();
            return reached() ? host : null;
        }, state);

        bool animate = window.Classes.Contains("motion");
        Press(inspect); // An empty address gives a local validation notice.
        if (animate)
        {
            await FrameAt(() => host.Fraction is > 0 and < 1 && scroll.Bounds.Y > top, "an opening notice");
            double partial = host.Fraction;
            Press(close);
            Require(host.Fraction == partial && !notice.IsHitTestVisible, "Dismissing a notice jumped or left it interactive.");
            Press(inspect);
            Require(host.Fraction == partial, "Reopening a notice jumped.");
        }
        else
            Require(host.Fraction == 1, "Reduced motion delayed the notice.");
        await FrameAt(() => host.Fraction == 1 && scroll.Bounds.Y > top && notice.IsHitTestVisible, "a visible notice");
        Press(close);
        if (!animate)
            Require(!notice.IsVisible, "Reduced motion delayed dismissal.");
        await FrameAt(() => !notice.IsVisible && host.Bounds.Height == 0 && scroll.Bounds.Y == top, "restored page position");
        Console.WriteLine($"PASS notice transitions and restored content position (motion={animate}).");
    }

    private static async Task CheckContactAndFocus(Window window)
    {
        var tab = (Button)window.FindControl<StackPanel>("NavBar")!.Children[0];
        var glaze = tab.GetVisualDescendants().OfType<PressGlaze>().Single();
        var line = window.GetVisualDescendants().OfType<Border>().Single(b => b.Name == "LinkFocusLine");
        var scale = (Avalonia.Media.ScaleTransform)line.RenderTransform!;
        var link = window.GetVisualDescendants().OfType<TextBox>().Single(b => AutomationProperties.GetAutomationId(b) == "ufd-link");
        (string Pixels, long Coverage) ContactFrame()
        {
            var size = new PixelSize((int)glaze.Bounds.Width, (int)glaze.Bounds.Height);
            using var bitmap = new RenderTargetBitmap(size);
            bitmap.Render(glaze);
            var pixels = new int[size.Width * size.Height];
            var pin = GCHandle.Alloc(pixels, GCHandleType.Pinned);
            try { bitmap.CopyPixels(new PixelRect(size), pin.AddrOfPinnedObject(), pixels.Length * 4, size.Width * 4); }
            finally { pin.Free(); }
            var digest = SHA256.HashData(MemoryMarshal.AsBytes(pixels.AsSpan()));
            return (Convert.ToHexString(digest), pixels.Sum(p => (long)((uint)p >> 24)));
        }
        var idle = ContactFrame();
        var point = glaze.TranslatePoint(new Point(10, 12), window)!.Value;
        window.MouseMove(point);
        window.MouseDown(point, MouseButton.Left);
        var pressed = ContactFrame();
        window.MouseUp(point, MouseButton.Left);
        bool motion = window.Classes.Contains("motion");
        Require((pressed != idle) == motion, "Contact paint did not follow the motion preference.");
        if (motion)
        {
            await Until(() =>
            {
                AvaloniaHeadlessPlatform.ForceRenderTimerTick(1);
                var sample = ContactFrame();
                return sample != pressed && sample != idle ? glaze : null;
            }, "a painted contact frame after a quick release");
            await Until(() =>
            {
                AvaloniaHeadlessPlatform.ForceRenderTimerTick(1);
                return ContactFrame() == idle ? glaze : null;
            }, "the contact wash to clear");
            window.MouseDown(point, MouseButton.Left);
            await Task.Delay(450);
            AvaloniaHeadlessPlatform.ForceRenderTimerTick(1);
            var held = ContactFrame();
            Require(held != idle, "The contact disappeared with the pointer still held down.");
            await Task.Delay(80);
            AvaloniaHeadlessPlatform.ForceRenderTimerTick(1);
            Require(ContactFrame() == held, "A held button should settle to a steady surface.");
            // Sample inside the routed event, after PressGlaze's tunnel handler.
            // MouseUp may pump several frames before returning on a loaded CI runner.
            (string Pixels, long Coverage)? released = null;
            void OnRelease(object? sender, PointerReleasedEventArgs args) => released = ContactFrame();
            tab.AddHandler(InputElement.PointerReleasedEvent, OnRelease, RoutingStrategies.Bubble, handledEventsToo: true);
            try { window.MouseUp(point, MouseButton.Left); }
            finally { tab.RemoveHandler(InputElement.PointerReleasedEvent, OnRelease); }
            Require(held.Coverage > 0 && released == held,
                $"Release changed the painted contact ({held.Coverage} to {released?.Coverage}).");
            await Until(() =>
            {
                AvaloniaHeadlessPlatform.ForceRenderTimerTick(1);
                return ContactFrame() == idle ? glaze : null;
            }, "long press to release cleanly");
        }
        link.Focus();
        if (motion)
        {
            await Until(() =>
            {
                AvaloniaHeadlessPlatform.ForceRenderTimerTick(1);
                return scale.ScaleX is > 0 and < 1 ? line : null;
            }, "a partial focus underline");
            var partial = scale.ScaleX;
            tab.Focus();
            Require(Math.Abs(scale.ScaleX - partial) < .01, "Reversing input focus snapped the underline.");
        }
        else
        {
            Require(scale.ScaleX == 1, "Reduced-motion focus did not paint immediately.");
            tab.Focus();
        }
        await Until(() =>
        {
            AvaloniaHeadlessPlatform.ForceRenderTimerTick(1);
            return scale.ScaleX == 0 ? line : null;
        }, "focus underline to retract");
        Console.WriteLine($"PASS contact paint, release and focus reversal (motion={motion}).");
    }

    private static void CheckArchiveFeedback()
    {
        string message = Localization.EngineMessage("便携组件完整性检查失败，已阻止运行: ffprobe.exe 的 SHA-256 校验失败");
        Require(message.Contains("ffprobe.exe") && message.Contains("SHA-256") &&
            (Localization.Language == "zh-CN" || !message.Contains("失败")), "Component integrity notice was not localized.");
        var row = new JobRow("fixture", (_, _) => Task.CompletedTask);
        var record = new JsonObject
        {
            ["phase"] = "complete", ["path"] = "lesson.zip", ["detail"] = "archive",
            ["archive_inspection"] = new JsonObject
            {
                ["zip_entries"] = 129, ["sampled_entries"] = 128, ["limited"] = true
            }
        };
        row.Update(record, true);
        var state = (TextBlock)row.Badge.Child!;
        string? tip = ToolTip.GetTip(state)?.ToString();
        Require(state.Text == Localization.T("已完成 · 检查受限") && tip != null &&
            tip.Contains("129") && tip.Contains("128"), "Limited inspection did not show the ZIP counts.");
        record["phase"] = "scanning";
        row.Update(record, true);
        Require(ToolTip.GetTip(state) == null, "Stale inspection report survived a phase change.");
        Console.WriteLine("PASS structured archive notice, sampled file count and tooltip reset.");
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

        await Button("我同意，开始使用");
        await Find<TextBlock>("网络状况");
        CheckArchiveFeedback();
        await CheckNavigationMotion(window);
        await CheckScaledNavigation(window);
        await CheckContactAndFocus(window);
        await CheckNoticeMotion(window);
        Require(Meter("ufd-speed") == "0 B/s" && Meter("ufd-network-peak") == "0 B/s" &&
            Meter("ufd-network-downloads") == "0 项", "The dashboard did not start idle.");
        await CaptureDashboard("network-idle");
        if (Environment.GetEnvironmentVariable("UFD_TEST_WEB_PLUGINS") == "1")
        {
            await Button("插件");
            await Until(() => window.GetVisualDescendants().OfType<Button>().FirstOrDefault(
                b => b.IsEffectivelyVisible && b.IsEffectivelyEnabled && Equals(b.Content, "安装")), "verified plugin options");
            await CaptureDashboard("plugin-market");
            await Button("安装");
            await Find<Button>("停用");
            await Button("停用");
            await Find<Button>("启用");
            await Button("卸载");
            await Until(() => !Directory.EnumerateFiles(Path.Combine(data, "web-plugins"), "pack-*.json").Any()
                ? window : null, "web plugin removal");
            await Button("识别扩展");
            await CaptureDashboard("discovery-extensions");
            await Button("网站适配");
            await CaptureDashboard("patch-sites");
            await Button("安装");
            await Find<Button>("停用");
            await Button("卸载");
            await Until(() => !Directory.EnumerateFiles(Path.Combine(data,"web-plugins"),"pack-*.json").Any()
                ? window : null,"site rule removal");
            await Button("语言包");
            await Button("安装");
            await Find<Button>("应用语言");
            await Button("应用语言");
            await Find<TextBlock>("语言已保存，下次启动 UFD 时生效。");
            await CaptureDashboard("patch-languages");
            await Button("卸载");
            await Until(() => !Directory.EnumerateFiles(Path.Combine(data,"web-plugins"),"pack-*.json").Any()
                ? window : null,"language removal");
            await Button("程序更新");
            await Find<Button>("打开离线清单");
            await CaptureDashboard("patch-updates");
            Console.WriteLine("PASS site packs, language selection, uninstall and independent program updates.");
            await Button("下载");
            await Find<TextBlock>("网络状况");
            Console.WriteLine("PASS install, disable and remove through the plugin tab.");
        }
        var idlePlot = Readout("ufd-network-trend").Bounds.Size;
        var queue = Readout("ufd-queue");
        var network = Readout("ufd-network-trend").GetVisualAncestors().OfType<Border>()
            .First(card => AutomationProperties.GetName(card) == "网络状况");
        Require(idlePlot.Height >= 70 && Math.Abs(network.Bounds.Height - queue.Bounds.Height) <= 1 &&
            network.Bounds.Top == queue.Bounds.Top, "The two dashboard columns are not aligned.");
        void CheckSectionRail(Button first, bool vertical)
        {
            var strip = (Panel)first.Parent!;
            var rail = (Border)strip.Parent!;
            var last = strip.Children[^1];
            var start = first.TranslatePoint(default, rail)!.Value;
            var end = last.TranslatePoint(new Point(last.Bounds.Width, last.Bounds.Height), rail)!.Value;
            Require(vertical ? last.Bounds.Top > first.Bounds.Top && last.Bounds.Left == first.Bounds.Left
                : last.Bounds.Top == first.Bounds.Top && last.Bounds.Left > first.Bounds.Left,
                "Section buttons did not follow the available width.");
            Require(Math.Abs(start.X - (rail.Bounds.Width - end.X)) <= 1 &&
                Math.Abs(start.Y - (rail.Bounds.Height - end.Y)) <= 1,
                $"Section rail has uneven outer padding: {start}, {end}, {rail.Bounds}.");
            if (vertical)
                Require(strip.Children.All(b => Math.Abs(b.Bounds.Width - first.Bounds.Width) <= 1),
                    "Stacked section buttons did not fill the same width.");
        }
        var nav = window.FindControl<StackPanel>("NavBar")!;
        ((Button)nav.Children[2]).RaiseEvent(new RoutedEventArgs(Avalonia.Controls.Button.ClickEvent));
        var batch = await Find<Button>("批量链接");
        await Task.Delay(370);
        CheckSectionRail(batch, true);
        await CaptureDashboard("section-rail");
        double originalWidth = window.Width;
        window.Width = 500;
        var lastSection = ((Panel)batch.Parent!).Children[^1];
        await Until(() => lastSection.Bounds.Top == batch.Bounds.Top && lastSection.Bounds.Left > batch.Bounds.Left ? batch : null,
            "compact batch rail");
        CheckSectionRail(batch, false);
        double originalHeight = window.Height;
        double originalScale = window.RenderScaling;
        window.SetRenderScaling(1.25);
        window.Width = 460;
        window.Height = 420;
        var recognize = await Find<Button>("识别批量链接");
        await Until(() => window.ClientSize == new Size(460, 420) &&
            recognize.TranslatePoint(new Point(0, recognize.Bounds.Height), window) is { } bottom &&
            bottom.Y <= window.FindControl<Border>("Footer")!.Bounds.Top ? recognize : null,
            "batch submission above the footer at minimum size and 125% scaling");
        CheckSectionRail(batch, false);
        window.SetRenderScaling(originalScale);
        window.Height = originalHeight;
        window.Width = originalWidth;
        await Until(() => lastSection.Bounds.Top > batch.Bounds.Top && lastSection.Bounds.Left == batch.Bounds.Left ? batch : null,
            "restored batch rail");
        await Button("设置");
        CheckSectionRail(await Find<Button>("传输与安全"), true);
        await Click(window, await Find<Button>("外观与存储"));
        var reduced = await Find<CheckBox>("减少动态效果");
        bool initialMotion = window.Classes.Contains("motion");
        await Click(window, reduced);
        Require(reduced.IsChecked == true, "The settings row did not toggle.");
        await Until(() => !window.Classes.Contains("motion") ? window : null, "the reduced-motion setting");
        await CheckNavigationMotion(window);
        await CheckContactAndFocus(window);
        await CheckNoticeMotion(window);
        await Button("设置");
        if (initialMotion)
        {
            await Button("外观与存储");
            await Click(window, await Find<CheckBox>("减少动态效果"));
            await Until(() => window.Classes.Contains("motion") ? window : null, "restored motion preference");
        }
        await Button("传输与安全");
        await Button("UltraFast");
        var config = Path.Combine(data, "settings.toml");
        await Until(() => File.Exists(config) && File.ReadAllText(config).Contains("performance = \"ultra-fast\"")
            ? new object() : null, "persisted UltraFast profile");
        await Button("加强安全");
        var warning = await Find<TextBlock>(OperatingSystem.IsWindows()
            ? "加强安全需要本机扫描器。请在下方选择，否则文件将留在待确认。"
            : "此平台暂未接入文件扫描器。加强安全会保留文件，无法完成交付。");
        await Button("默认安全");
        await Until(() => !warning.IsVisible && File.ReadAllText(config).Contains("security = \"standard\"")
            ? new object() : null, "restored standard security and hidden hold notice");
        Console.WriteLine("PASS Enhanced without a scanner warns before downloading and clears after switching back.");
        var disclose = await Until(() => window.GetVisualDescendants().OfType<Expander>()
            .FirstOrDefault(item => Equals(item.Header, "扫描器与会话权限") && item.IsEffectivelyVisible), "scanner preferences");
        // The disclosure starts collapsed. Its header is the entire visible control.
        await Click(window, disclose);
        var local = await Find<CheckBox>("允许本次会话访问本地网络");
        await Click(window, local);
        Require(local.IsChecked == true, "The session permission row did not toggle.");

        await Button("下载");
        var input = await Until(() => window.GetVisualDescendants().OfType<TextBox>()
            .FirstOrDefault(control => AutomationProperties.GetAutomationId(control) == "ufd-link"), "link input");
        input.Text = fixture;
        await Button("识别链接");
        await Find<CheckBox>("notes.txt");
        var grouped = MainWindow.IndexModels(JsonNode.Parse("""
            [{"url":"https://example.org/A/model-00001-of-00003.safetensors"},
             {"url":"https://example.org/A/model-00003-of-00003.safetensors"},
             {"url":"https://example.org/B/model-00001-of-00003.safetensors"},
             {"url":"https://example.org/A/tokenizer.json"}]
            """)!.AsArray());
        Require(grouped.Groups.Count == 2 && grouped.Groups[0].Count == 3 && grouped.Groups[0].Parts.Count == 2 &&
            grouped.Support.SequenceEqual(new[] {3}), "Model shard folders, gaps or support files were lost");
        Require(MainWindow.CountCollectionChanges(JsonNode.Parse("""
            [{"url":"https://example.org/a","sha256":"old"},{"url":"https://example.org/b"}]
            """)!.AsArray(),JsonNode.Parse("""
            [{"url":"https://example.org/a","sha256":"new"},{"url":"https://example.org/b"},{"url":"https://example.org/c"}]
            """)!.AsArray()) == 2, "Collection additions and changes were not counted correctly");
        var beforeRefresh = JsonNode.Parse("""
            [{"url":"https://example.org/movie.mp4?sig=a","kind":"video","title":"movie","refresh_key":"movie","bytes":50},
             {"url":"https://example.org/document.pdf","kind":"file","sha256":"original"},
             {"url":"https://example.org/audio?sig=old","kind":"audio","refresh_key":"audio"}]
            """)!.AsArray();
        var afterRefresh = JsonNode.Parse("""
            [{"url":"https://example.org/document.pdf","kind":"file","sha256":"edited"},
             {"url":"https://example.org/audio?sig=1","kind":"audio","refresh_key":"audio"},
             {"url":"https://example.org/movie.mp4?sig=b","kind":"video","title":"movie","refresh_key":"movie","bytes":50},
             {"url":"https://example.org/audio?sig=2","kind":"audio","refresh_key":"audio"}]
            """)!.AsArray();
        var matched = MainWindow.MatchMaterials(beforeRefresh, afterRefresh);
        Require(matched.Count == 1 && matched[0] == 2 &&
            MainWindow.CountCollectionChanges(beforeRefresh, afterRefresh) == 3,
            "Rotating signatures, changed files or ambiguous tracks were misidentified.");
        afterRefresh[2]!["bytes"] = 49;
        Require(MainWindow.MatchMaterials(beforeRefresh, afterRefresh).Count == 0, "A different size must require confirmation.");
        Console.WriteLine("PASS selection and collection matching across reorder, signatures, changed content and ambiguous tracks.");
        await Button("智能合集");
        await Find<CheckBox>("按原始顺序编号");
        await CaptureDashboard("collection-options");
        await Button("智能合集");
        await Click(window, await Find<Button>("音频"));
        var song = await Find<CheckBox>("theme.wav");
        if (initialMotion)
        {
            var row = (Grid)song.Parent!;
            await Until(() =>
            {
                AvaloniaHeadlessPlatform.ForceRenderTimerTick(1);
                return row.Opacity is > .76 and < 1 ? row : null;
            }, "the filtered audio row sliding into view");
        }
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
        Require(!window.GetVisualDescendants().OfType<CheckBox>().Any(c => AutomationProperties.GetName(c) == "notes.txt"),
            "Refresh lost the audio category.");
        await Button("已选");
        var review = await Find<CheckBox>("theme.wav");
        Require(review.IsChecked == true && !window.GetVisualDescendants().OfType<CheckBox>()
            .Any(c => AutomationProperties.GetName(c) == "notes.txt"), "Review includes an unselected asset.");
        await CaptureDashboard("only-selected");
        await Click(window, review);
        await Find<TextBlock>("还没有勾选素材");
        await Button("音频");
        await Click(window, await Find<CheckBox>("theme.wav"));
        Console.WriteLine("PASS selected-only review and deselection without losing the current category on refresh.");
        await Button("全部");
        Require((await Find<CheckBox>("theme.wav")).IsChecked == true, "Switching filters lost the user's selection.");
        await Button("下载所选");
        await Button("查看队列");
        await Find<TextBlock>("已完成");
        await Button("下载诊断");
        await Find<Button>("收起诊断");
        await CaptureDashboard("job-insights");
        await Button("收起诊断");
        Require(!window.FindControl<ContentControl>("SelectionTray")!.IsEffectivelyVisible,
            "Asset commands stayed visible in the download queue.");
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
        Require(chart.Bounds.Width > 300 && chart.Bounds.Size == idlePlot,
            $"Starting a download resized the plot: {idlePlot} to {chart.Bounds.Size}.");
        void CheckLens(bool compact)
        {
            var lens = window.FindControl<Border>("Lens")!;
            var island = window.FindControl<Border>("Island")!;
            var first = window.FindControl<StackPanel>("NavBar")!.Children[0];
            var origin = lens.TranslatePoint(default, island)!.Value;
            var inset = (island.Bounds.Height - lens.Bounds.Height) / 2;
            if (compact)
            {
                var glyph = first.GetVisualDescendants().OfType<Ufd.Desktop.Design.Glyph>().First();
                var center = glyph.TranslatePoint(new Point(glyph.Bounds.Width / 2, glyph.Bounds.Height / 2), lens)!.Value;
                Require(Math.Abs(center.X - lens.Bounds.Width / 2) <= 1 && Math.Abs(center.Y - lens.Bounds.Height / 2) <= 1,
                    $"Compact navigation glyph is off-center at {center} in {lens.Bounds}.");
            }
            Require(Math.Abs(origin.X - inset) < .6 && Math.Abs(origin.Y - inset) < .6 &&
                Math.Abs(lens.Bounds.Width + 2 * inset - first.Bounds.Width) < .6 &&
                lens.CornerRadius.TopLeft * 2 == lens.Bounds.Height &&
                (!compact || Math.Abs(lens.Bounds.Width - lens.Bounds.Height) < .6),
                $"Navigation geometry: compact={compact}, origin={origin}, lens={lens.Bounds}, island={island.Bounds}, tab={first.Bounds}.");
        }
        CheckLens(false);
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
        window.Height = 420;
        await Button("查看队列");
        var remaining = (await Find<TextBlock>("theme.wav")).GetVisualAncestors().OfType<Border>()
            .First(card => card.Classes.Contains("queueEntry"));
        var viewport = window.FindControl<ScrollViewer>("Scroll")!;
        await Until(() => remaining.TranslatePoint(default, viewport) is { } origin &&
            origin.Y >= 0 && origin.Y + remaining.Bounds.Height <= viewport.Viewport.Height + 1
            ? remaining : null, "the first job and its actions after jumping to the queue");
        window.Height = 720;
        await Until(() => window.ClientSize == new Size(500, 720) && queue.Bounds.Top > network.Bounds.Top &&
            viewport.Extent.Height <= viewport.Viewport.Height && queue.TranslatePoint(new Point(0, queue.Bounds.Height), window) is { } end &&
            end.Y <= window.FindControl<Border>("Footer")!.Bounds.Top
            ? queue : null, "the full single-job queue above the compact footer");
        window.Height = 520;
        await Until(() => window.ClientSize.Width < 600 && window.FindControl<StackPanel>("NavBar")!.Children[0].Bounds.Width == 48
            && chart.Bounds.Width > 295 && chart.Bounds.Width < 455
            && chart.TranslatePoint(default, window)?.Y > Readout("ufd-speed").TranslatePoint(default, window)?.Y
            ? new object() : null, "stacked compact network plot");
        CheckLens(true);
        await CaptureDashboard("network-compact", compact: true);
        await Button("素材");
        await CheckSelectionTray(window, await Find<Button>("下载所选"));
        Require(window.ClientSize.Width < 600, "The compact layout was not exercised.");
        Console.WriteLine("PASS the network dashboard used real download rates, kept the recent peak and stacked at compact width.");
        Console.WriteLine("PASS offscreen Skia frames, UltraFast settings, download queue, ETA, removal and re-adding, and compact layout.");
    }

    private static async Task CheckSelectionTray(Window window, Button submit)
    {
        var scroll = window.FindControl<ScrollViewer>("Scroll")!;
        var tray = window.FindControl<ContentControl>("SelectionTray")!;
        var original = window.ClientSize;
        window.Width = 460;
        window.Height = 420;
        await Until(() => window.ClientSize.Width == 460 && scroll.Extent.Height > scroll.Viewport.Height
            && tray.Bounds.Height > 0 ? tray : null, "scrollable assets at minimum width");
        scroll.Offset = default;
        await Task.Delay(120);
        var start = submit.TranslatePoint(default, window)!.Value;
        var viewportEnd = scroll.TranslatePoint(new Point(0, scroll.Bounds.Height), window)!.Value.Y;
        var first = scroll.GetVisualDescendants().OfType<CheckBox>().First(b => b.Classes.Contains("asset") && b.IsEffectivelyVisible);
        var firstTop = first.TranslatePoint(default, scroll)!.Value.Y;
        Require(firstTop >= 0 && firstTop + first.Bounds.Height <= scroll.Viewport.Height + 1,
            $"The first material is clipped at minimum size ({firstTop}+{first.Bounds.Height} vs {scroll.Viewport.Height}).");
        Require(start.Y >= viewportEnd && new Rect(window.ClientSize).Contains(new Rect(start, submit.Bounds.Size)),
            "The asset action overlaps the viewport or is clipped.");
        scroll.Offset = new Vector(0, scroll.Extent.Height);
        await Until(() => scroll.Offset.Y > 0 ? scroll : null, "bottom of the asset list");
        await Task.Delay(120);
        Require(submit.TranslatePoint(default, window) == start, "Asset action moved while scrolling the list.");
        scroll.Offset = default;
        window.Width = original.Width;
        window.Height = original.Height;
        Console.WriteLine("PASS asset confirmation stays reachable at both ends of a compact list.");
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

    private static void DragDivider(Window view, Slider slider)
    {
        var center = slider.TranslatePoint(new Point(slider.Bounds.Width / 2, slider.Bounds.Height / 2), view)!.Value;
        var end = center + new Vector(slider.Bounds.Width / 4, 0);
        view.MouseMove(center);
        view.MouseDown(center, MouseButton.Left);
        view.MouseMove(end);
        view.MouseUp(end, MouseButton.Left);
        Require(Math.Abs(slider.Value - 75) < .5, "The divider did not follow the pointer.");
    }

    // A moving thumb alone does not prove that the compositor updated the source clip.
    // Use two flat colors so this runs without a GPU or the optional video tools.
    private static async Task CheckComparison()
    {
        static Image Swatch(Avalonia.Media.IBrush color) => new()
        {
            Height = 132, Stretch = Avalonia.Media.Stretch.Fill,
            Source = new Avalonia.Media.DrawingImage
            {
                Drawing = new Avalonia.Media.GeometryDrawing
                {
                    Geometry = new Avalonia.Media.RectangleGeometry(new Rect(0, 0, 400, 132)), Brush = color
                }
            }
        };
        var original = Swatch(Avalonia.Media.Brushes.Teal);
        var output = Swatch(Avalonia.Media.Brushes.SteelBlue);
        var frames = new FrameComparison(original, output);
        var view = new Window { Width = 800, Height = 440, Content = new StackPanel { Children = { frames.Modes, frames } } };
        frames.ShowOriginal(true);
        view.Show();
        try
        {
            var slider = await Until(() => frames.GetVisualDescendants().OfType<Slider>()
                .SingleOrDefault(s => s.Bounds.Width > 700), "frame comparison");
            async Task CheckBoundary()
            {
                await Task.Delay(80);
                AvaloniaHeadlessPlatform.ForceRenderTimerTick(2);
                using var image = view.CaptureRenderedFrame() ?? throw new InvalidOperationException("Missing comparison frame.");
                var origin = slider.TranslatePoint(default, view)!.Value;
                var line = (int)Math.Round(origin.X + slider.Bounds.Width * slider.Value / 100);
                var y = (int)origin.Y + 25;
                using var pixels = image.Lock();
                int Pixel(int x) => Marshal.ReadInt32(pixels.Address, y * pixels.RowBytes + 4 * x);
                int left = Pixel((int)origin.X + 20), right = Pixel((int)origin.X + (int)slider.Bounds.Width - 20);
                Require(left != right && Pixel(line - 5) == left && Pixel(line + 5) == right,
                    $"The rendered source boundary did not match the thumb at {slider.Value:F1}%.");
            }
            await CheckBoundary();
            DragDivider(view, slider);
            await CheckBoundary();
            slider.Focus();
            view.KeyPress(Key.Left, RawInputModifiers.None, PhysicalKey.ArrowLeft, "ArrowLeft");
            view.KeyRelease(Key.Left, RawInputModifiers.None, PhysicalKey.ArrowLeft, "ArrowLeft");
            Require(Math.Abs(slider.Value - 74) < .5, "The keyboard did not move the divider.");
            await CheckBoundary();
            var modes = frames.Modes.GetVisualDescendants().OfType<Button>().ToArray();
            await Click(view, modes[1], verifyPaint: false);
            await Until(() => !slider.IsVisible && original.Bounds.Width is > 300 and < 400 &&
                Math.Abs(original.Bounds.Width - output.Bounds.Width) <= 1 ? original : null, "paired comparison frames");
            view.Width = 460;
            await Until(() => original.Bounds.Width > 420 && output.TranslatePoint(default, original)?.Y >= original.Bounds.Height
                ? original : null, "stacked comparison frames");
            await Click(view, modes[0], verifyPaint: false);
            await Until(() => slider.IsVisible && slider.Bounds.Width is > 420 and <= 460 ? slider : null, "compact slider");
            Require(Math.Abs(slider.Value - 74) < .5, "Changing the layout reset the divider position.");
            await CheckBoundary();
            Console.WriteLine("PASS rendered wipe, pointer, keyboard and responsive paired frame comparison.");
        }
        finally { view.Close(); }
    }

    private static async Task CheckVsrDialog(IClassicDesktopStyleApplicationLifetime desktop, Window window, string data,
        bool encode, bool previews)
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
        if (previews || encode)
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
                Require(player.WindowDecorations == WindowDecorations.BorderOnly, "The media viewer used a native title bar.");
                if (!partial)
                {
                    player.Width = 460;
                    player.Height = 420;
                    var previous = image.Source;
                    position.Value = Math.Min(.2m, position.Maximum);
                    await Click(player, await Find<Button>(player, "查看此帧"), verifyPaint: false);
                    await Until(() => image.Source != previous ? image : null, "seeking the preview in a small window");
                }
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
        Require(dialog.WindowDecorations == WindowDecorations.BorderOnly, "The RTX dialog used a native title bar.");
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
            var slider = await Find<Slider>(comparison, "画面对比分界线");
            await Until(() => slider.Bounds.Width > 200 ? slider : null, "comparison slider layout");
            DragDivider(comparison, slider);
            await Click(comparison, await Find<Button>(comparison, "并排对比"), verifyPaint: false);
            await Until(() => !slider.IsVisible && original.Bounds.Width > 0 &&
                Math.Abs(original.Bounds.Width - current.Bounds.Width) <= 1 ? original : null, "paired comparison frames");
            await Click(comparison, await Find<Button>(comparison, "滑动对比"), verifyPaint: false);
            Require(slider.IsVisible && Math.Abs(slider.Value - 75) < 1, "Toggling the comparison lost the divider position.");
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
