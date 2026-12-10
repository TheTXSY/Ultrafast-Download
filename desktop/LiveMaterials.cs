using System.Text.Json;
using System.Text.Json.Nodes;
using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Platform.Storage;
using Microsoft.Web.WebView2.Core;
using SkiaSharp;
using static Ufd.Desktop.Design;

namespace Ufd.Desktop;

public partial class MainWindow
{
    private LiveWebControl? liveWeb;
    private Uri? liveMaterialSource;
    private bool IsLiveMaterials => liveMaterialSource?.Equals(WebAddress(source)) == true;

    private static Uri? WebAddress(string? address) =>
        Uri.TryCreate(address, UriKind.Absolute, out var uri) &&
        uri.Scheme is "http" or "https" && uri.UserInfo.Length == 0 ? uri : null;

    private async Task OpenLivePage(Uri address)
    {
        if (!OperatingSystem.IsWindows())
            throw new IOException(T("实时网页预览目前支持 Windows。"));
        var browser = liveWeb ??= BuildLiveWorkspace();
        bool samePage = address.Equals(WebAddress(browser.Web?.Source));
        SetLiveVisible(true);
        try
        {
            if (samePage && browser.PickerReady)
                await SeedLivePicker(browser);
            else if (!samePage)
                await browser.NavigateAsync(address);
        }
        catch
        {
            if (browser.Web == null)
                CloseLivePage();
            throw;
        }
    }

    private LiveWebControl BuildLiveWorkspace()
    {
        var web = new LiveWebControl(Path.Combine(root, "Web Preview"), () => local);
        AutomationProperties.SetName(web, T("UFD 实时网页"));
        var address = new TextBox { PlaceholderText = T("网页地址") };
        AutomationProperties.SetName(address, T("实时网页地址"));
        var status = Text(T("正在启动网页预览…"), 12, Muted);
        var back = Button(T("后退"), () => { if (web.Web?.CanGoBack == true) web.Web.GoBack(); }, "flat");
        var forward = Button(T("前进"), () => { if (web.Web?.CanGoForward == true) web.Web.GoForward(); }, "flat");
        var refresh = Button(T("刷新"), () => web.Web?.Reload(), "flat");
        var go = Button(T("打开"), () => Do(Go), "surface");
        async Task Go()
        {
            var destination = WebAddress(AddressFromShare(address.Text ?? ""))
                ?? throw new IOException(T("请输入完整的 HTTP 或 HTTPS 地址。"));
            await web.NavigateAsync(destination);
        }
        address.KeyDown += (_, e) =>
        {
            if (e.Key != Key.Enter)
                return;
            e.Handled = true;
            Do(Go);
        };
        var list = BusyButton(T("素材列表"), T("正在收集…"), () => ReadLiveMaterials(web), "primary");
        var save = BusyButton(T("保存框内画面"), T("正在保存…"), () => SaveLiveCrop(web), "surface");
        var close = Button(T("关闭网页"), CloseLivePage, "flat");
        void Update(string? message)
        {
            if (web.Web?.Source is { } current && WebAddress(current) != null && !address.IsFocused)
                address.Text = current;
            back.IsEnabled = web.Web?.CanGoBack == true;
            forward.IsEnabled = web.Web?.CanGoForward == true;
            refresh.IsEnabled = web.Web != null;
            list.IsEnabled = web.PickerReady;
            save.IsEnabled = web.PickerReady;
            if (message != null)
                status.Text = message;
        }
        web.Changed += Update;
        web.PickerLoaded += () => Do(() => SeedLivePicker(web));
        Update(null);

        var bar = Columns("Auto,*,Auto", Row(1, back, forward, refresh), address, go);
        var commands = AdaptivePair(status, Actions(save, list, close), 580);
        var frame = new Border { Background = Avalonia.Media.Brush.Parse("#EAF1F0"), BorderBrush = Edge,
            BorderThickness = new Thickness(1), Child = web };
        var content = new Grid { RowDefinitions = new RowDefinitions("Auto,*,Auto"), RowSpacing = 6 };
        content.Children.Add(bar);
        Grid.SetRow(frame, 1);
        content.Children.Add(frame);
        Grid.SetRow(commands, 2);
        content.Children.Add(commands);
        LiveHost.Content = content;
        PositionChanged += LiveParentMoved;
        return web;
    }

    private void LiveParentMoved(object? sender, PixelPointEventArgs e) => liveWeb?.ParentMoved();

    private void SetLiveVisible(bool visible)
    {
        if (LiveHost.IsVisible == visible)
            return;
        LiveHost.IsVisible = visible;
        Scroll.IsVisible = !visible;
        liveWeb?.SetBrowserVisible(visible);
    }

    private void CloseLivePage()
    {
        SetLiveVisible(false);
        PositionChanged -= LiveParentMoved;
        liveWeb?.CloseBrowser();
        liveWeb = null;
        LiveHost.Content = null;
    }

    private async Task SeedLivePicker(LiveWebControl browser)
    {
        if (!browser.PickerReady || discovery?["assets"] is not JsonArray assets ||
            WebAddress(source)?.Equals(WebAddress(browser.Web?.Source)) != true)
            return;
        var seed = chosen.Order().Take(96).Select(i => new
        {
            asset = new { url = Str(assets[i], "url"), kind = Str(assets[i], "kind"), name = Str(assets[i], "title") },
            format = visualFormats.GetValueOrDefault(i)
        });
        await browser.PickerAsync($"sync({JsonSerializer.Serialize(seed)})");
    }

    private async Task ReadLiveMaterials(LiveWebControl browser)
    {
        var packet = await browser.ReadMaterialsAsync() ?? throw new IOException(T("没有读到网页素材。"));
        if (packet["page"] is not JsonObject rendered || rendered["assets"] is not JsonArray renderedAssets ||
            WebAddress(Str(rendered, "url")) is not { } address)
            throw new IOException(T("网页素材格式无效。"));
        var catalog = await core.Call("rendered-assets", new { page = rendered });
        if (catalog?["assets"] is not JsonArray incoming || browser != liveWeb || !LiveHost.IsVisible ||
            !address.Equals(WebAddress(browser.Web?.Source)))
            return;
        ++lookup;
        liveMaterialSource = address;
        if (WebAddress(source)?.Equals(address) != true || discovery?["assets"] is not JsonArray current)
        {
            current = incoming;
            SetDiscovery(catalog, address.AbsoluteUri);
        }
        else
        {
            AddDiscoveredMaterials(current, incoming, refresh: false);
            if (current.Count > 0)
                discovery!["note"] = null;
        }

        var indices = new Dictionary<string, int>(StringComparer.Ordinal);
        for (int i = 0; i < current.Count; i++)
            indices.TryAdd(Str(current[i], "url"), i);
        int? Index(JsonNode? index)
        {
            if (index is not JsonValue value || !value.TryGetValue<int>(out var i) || i < 0 || i >= renderedAssets.Count)
                return null;
            return indices.TryGetValue(Str(renderedAssets[i], "url"), out var matched) ? matched : null;
        }
        chosen.Clear();
        visualFormats.Clear();
        foreach (var entry in packet["selected"]?.AsArray() ?? [])
            if (Index(entry) is int i)
                chosen.Add(i);
        foreach (var entry in packet["formats"]?.AsArray() ?? [])
            if (Index(entry?["index"]) is int i && chosen.Contains(i)
                && Str(current[i], "kind") is "video" or "playlist"
                && Str(entry, "kind") is "original-audio" or "clip")
                visualFormats[i] = Str(entry, "kind");
        visualMode = false;
        clipSlot?.Children.Clear();
        Navigate(1, false);
    }

    private async Task SaveLiveCrop(LiveWebControl browser)
    {
        var packet = await browser.PickerAsync("read()");
        if (packet?["area"] is not JsonObject area)
            throw new IOException(T("请先在网页上拖框选取画面。"));
        var bounds = new Rect(area["x"]!.GetValue<double>(), area["y"]!.GetValue<double>(),
            area["width"]!.GetValue<double>(), area["height"]!.GetValue<double>());
        if (bounds.X < 0 || bounds.Y < 0 || bounds.Width <= 0 || bounds.Height <= 0 ||
            bounds.Right > 1 + 1e-9 || bounds.Bottom > 1 + 1e-9)
            throw new IOException(T("当前选区无效，请重新框选。"));
        using var png = new MemoryStream();
        var page = browser.Web!;
        var sourceAtCapture = page.Source;
        await browser.PickerAsync("setVisible(false)");
        try { await page.CapturePreviewAsync(CoreWebView2CapturePreviewImageFormat.Png, png); }
        finally { if (browser.PickerReady && page.Source == sourceAtCapture) await browser.PickerAsync("setVisible(true)"); }
        if (page.Source != sourceAtCapture)
            throw new IOException(T("网页已切换，请重新选择要保存的画面。"));
        var type = new FilePickerFileType(T("PNG 图片")) { Patterns = ["*.png"] };
        var destination = await StorageProvider.SaveFilePickerAsync(new FilePickerSaveOptions
        {
            Title = T("保存框内画面"), SuggestedFileName = T("UFD 网页选区.png"), DefaultExtension = "png", FileTypeChoices = [type]
        });
        if (destination == null)
            return;
        png.Position = 0;
        using var bitmap = SKBitmap.Decode(png) ?? throw new IOException(T("无法读取网页画面。"));
        await using var output = await destination.OpenWriteAsync();
        VisualSelectionSurface.SaveCrop(bitmap, bounds, output);
        Alert(T("框内画面已保存。"), false);
    }
}
