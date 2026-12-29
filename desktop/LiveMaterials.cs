using System.Text.Json;
using System.Text.Json.Nodes;
using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Input.Platform;
using Avalonia.Platform.Storage;
using Microsoft.Web.WebView2.Core;
using SkiaSharp;
using static Ufd.Desktop.Design;

namespace Ufd.Desktop;

public partial class MainWindow
{
    private WebProfiles? webProfiles;
    private LiveWebControl? liveWeb;
    private (Uri Page, Uri Target)? locate;
    private Uri? liveMaterialSource;
    private JsonNode? seededDiscovery;
    private Dictionary<string, int> seededMaterials = new(StringComparer.Ordinal);
    private bool IsLiveMaterials => liveMaterialSource?.Equals(WebAddress(source)) == true;

    private static Uri? WebAddress(string? address) =>
        Uri.TryCreate(address, UriKind.Absolute, out var uri) &&
        uri.Scheme is "http" or "https" && uri.UserInfo.Length == 0 ? uri : null;

    private async Task LocateLive(Uri pageAddress, Uri asset)
    {
        locate = (pageAddress, asset);
        try { await OpenLivePage(pageAddress); }
        catch { locate = null; throw; }
    }

    private async Task OpenLivePage(Uri address)
    {
        if (!OperatingSystem.IsWindows())
            throw new IOException(T("实时网页预览目前支持 Windows。"));
        var fresh = liveWeb == null;
        var browser = liveWeb ??= BuildLiveWorkspace();
        bool samePage = address.Equals(WebAddress(browser.Web?.Source));
        try
        {
            SetLiveVisible(true);
            if (fresh)
            {
                await LoadWebFilters(browser);
                if (browser != liveWeb)
                    return;
            }
            if (samePage && browser.PickerReady)
                await SeedLivePicker(browser);
            if (!samePage)
                await browser.NavigateAsync(address);
        }
        catch
        {
            if (browser == liveWeb && browser.Web == null)
                CloseLivePage();
            throw;
        }
    }

    private LiveWebControl BuildLiveWorkspace()
    {
        var profiles = webProfiles ??= new WebProfiles(ShellPath(root));
        var web = new LiveWebControl(profiles, () => local) { ReducedMotion = reduceMotion };
        AutomationProperties.SetName(web, T("UFD 实时网页"));
        var address = new TextBox { PlaceholderText = T("网页地址") };
        string displayedSource = "";
        AutomationProperties.SetName(address, T("实时网页地址"));
        var status = Text(T("正在启动网页预览…"), 12, Muted);
        var back = Button(T("后退"), () => { if (web.Web?.CanGoBack == true) web.Web.GoBack(); }, "flat");
        var forward = Button(T("前进"), () => { if (web.Web?.CanGoForward == true) web.Web.GoForward(); }, "flat");
        var refresh = Button(T("刷新"), () => { if (web.Busy) web.Web?.Stop(); else web.Web?.Reload(); }, "flat");
        var copy = BusyButton(T("复制网址"), T("正在复制…"), async () =>
        {
            if (web.Current is { } current && Clipboard is { } clipboard)
            {
                await clipboard.SetTextAsync(current.AbsoluteUri);
                status.Text = T("已复制网址。");
            }
        }, "flat");
        SetGlyph(copy, "link", T("复制网址"));
        var go = Button(T("打开"), () => Do(Go), "surface");
        SetGlyph(back, "back", T("后退"));
        SetGlyph(forward, "arrow", T("前进"));
        SetGlyph(refresh, "refresh", T("刷新"));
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
        var exports = PageExports(web);
        var save = BusyButton(T("保存框内画面"), T("正在保存…"), () => SaveLiveCrop(web), "surface");
        var close = Button(T("关闭网页"), CloseLivePage, "flat");
        SetGlyph(close, "close", T("关闭网页"));
        close.Classes.Add("close");
        close.Height = 42;
        save.Content = Row(7, Icon("crop"), Text(T("保存框内画面")));
        list.Content = Row(7, Icon("assets", Avalonia.Media.Brushes.White), Text(T("素材列表"), 14, Avalonia.Media.Brushes.White, true));
        void Update(string? message)
        {
            if (web.Web?.Source is { } current && WebAddress(current) != null && displayedSource != current)
                address.Text = displayedSource = current;
            back.IsEnabled = web.Web?.CanGoBack == true;
            forward.IsEnabled = web.Web?.CanGoForward == true;
            refresh.IsEnabled = web.Web != null;
            copy.IsEnabled = web.Current != null;
            if (web.Busy != refresh.Classes.Contains("loading"))
            {
                refresh.Classes.Set("loading", web.Busy);
                SetGlyph(refresh, web.Busy ? "close" : "refresh", web.Busy ? T("停止载入") : T("刷新"));
            }
            list.IsEnabled = web.PickerReady && !web.SigningIn;
            save.IsEnabled = exports.IsEnabled = web.PickerReady && !web.SigningIn;
            if (message != null)
                status.Text = message;
        }
        web.Changed += Update;
        web.PickerLoaded += () => Do(() => SeedLivePicker(web));
        Update(null);

        var bar = Columns("Auto,*,Auto,Auto,Auto", Row(1, back, forward, refresh), address, copy, go, close);
        bar.ColumnSpacing = 7;
        var note = new ScrollViewer { Content = status, MaxHeight = 50, VerticalAlignment = Avalonia.Layout.VerticalAlignment.Center };
        var commands = AdaptivePair(note, Actions(exports, save, list), Language == DefaultLanguage ? 665 : 815);
        var frame = new Border { Background = Palette.Brush("#EAF1F0"), BorderBrush = Edge,
            BorderThickness = new Thickness(1), Child = web };
        var workspace = WebWorkspace(web, profiles, frame, out var ribbon);
        var content = new Grid { RowDefinitions = new RowDefinitions("Auto,Auto,*,Auto"), RowSpacing = 6 };
        var addressBar = Card(bar, 6);
        addressBar.CornerRadius = new CornerRadius(14);
        content.Children.Add(addressBar);
        Grid.SetRow(ribbon, 1);
        content.Children.Add(ribbon);
        Grid.SetRow(workspace, 2);
        content.Children.Add(workspace);
        Grid.SetRow(commands, 3);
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
        SelectionTray.IsVisible = !visible && SelectionTray.Content != null;
        liveWeb?.SetBrowserVisible(visible);
    }

    private void CloseLivePage()
    {
        locate = null;
        SetLiveVisible(false);
        PositionChanged -= LiveParentMoved;
        liveWeb?.CloseBrowser();
        liveWeb = null;
        seededDiscovery = null;
        seededMaterials.Clear();
        LiveHost.Content = null;
    }

    private async Task SeedLivePicker(LiveWebControl browser)
    {
        var result = discovery;
        if (!browser.PickerReady || browser.SigningIn || result?["assets"] is not JsonArray assets ||
            WebAddress(source)?.Equals(WebAddress(browser.Web?.Source)) != true)
            return;
        static object PickerAsset(JsonNode? asset) =>
            new { url = Str(asset, "url"), kind = Str(asset, "kind"), name = Str(asset, "title") };
        var indexed = chosen.Order().Where(i => (uint)i < (uint)assets.Count && WebAddress(Str(assets[i], "url")) != null)
            .DistinctBy(i => Str(assets[i], "url")).Take(96).ToDictionary(i => Str(assets[i], "url"), i => i, StringComparer.Ordinal);
        var seed = indexed.Values.Select(i => new
        {
            asset = PickerAsset(assets[i]),
            format = visualFormats.GetValueOrDefault(i)
        });
        var videos = assets.Where(asset => (Str(asset, "kind") is "video" or "playlist") &&
                WebAddress(Str(asset, "url")) != null).DistinctBy(asset => Str(asset, "url")).Take(2).ToArray();
        var fallback = videos.Length == 1 ? PickerAsset(videos[0]) : null;
        await browser.PickerAsync($"sync({JsonSerializer.Serialize(seed)}, {JsonSerializer.Serialize(fallback)})");
        if (browser == liveWeb && result == discovery)
        {
            seededDiscovery = result;
            seededMaterials = indexed;
            if (locate is { } point && point.Page.Equals(WebAddress(browser.Web?.Source)))
            {
                locate = null;
                var located = await browser.PickerAsync($"locate({JsonSerializer.Serialize(point.Target.AbsoluteUri)})");
                if (located?.GetValue<bool>() != true && browser == liveWeb)
                    Alert(T("页面当前没有显示这项素材，仍可从列表下载。"), false);
            }
        }
    }

    private async Task ReadLiveMaterials(LiveWebControl browser)
    {
        var revision = browser.Revision;
        var packet = await browser.ReadMaterialsAsync() ?? throw new IOException(T("没有读到网页素材。"));
        if (packet["page"] is not JsonObject rendered ||
            WebAddress(Str(rendered, "url")) is not { } address)
            throw new IOException(T("网页素材格式无效。"));
        var validated = await core.Call("rendered-assets", new { page = rendered });
        var catalog = validated?["page"];
        if (catalog?["assets"] is not JsonArray incoming || validated?["indices"] is not JsonArray mapped ||
            browser != liveWeb || revision != browser.Revision || !LiveHost.IsVisible ||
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
            if (index is not JsonValue value || !value.TryGetValue<int>(out var i) || (uint)i >= (uint)mapped.Count ||
                mapped[i] is not JsonValue match || !match.TryGetValue<int>(out var canonical) || (uint)canonical >= (uint)incoming.Count)
                return null;
            string url = Str(incoming[canonical], "url");
            if (seededDiscovery == discovery && seededMaterials.TryGetValue(url, out var seeded))
                return seeded;
            return indices.TryGetValue(url, out var matched) ? matched : null;
        }
        if (seededDiscovery == discovery)
            foreach (int i in seededMaterials.Values)
            {
                chosen.Remove(i);
                visualFormats.Remove(i);
            }
        var unmatched = 0;
        foreach (var entry in packet["selected"]?.AsArray() ?? [])
            if (Index(entry) is int i)
                chosen.Add(i);
            else
                unmatched++;
        foreach (var entry in packet["formats"]?.AsArray() ?? [])
            if (Index(entry?["index"]) is int i && chosen.Contains(i)
                && Str(current[i], "kind") is "video" or "playlist"
                && Str(entry, "kind") is "original-audio" or "clip")
                visualFormats[i] = Str(entry, "kind");
        visualMode = false;
        // A list filter from the earlier visit must not hide the new web selection.
        if (chosen.Count > 0) { category = "all"; assetSearch = ""; }
        ReleaseClip();
        viewingBasket = false;
        Navigate(1, false);
        if (chosen.Count > 0)
        {
            int first = chosen.Min();
            if (chosen.Count == 1 && unmatched == 0 && visualFormats.GetValueOrDefault(first) == "clip")
                OpenClip(current[first]!, first);
            else
                FocusRow(first);
        }
        if (unmatched > 0)
            Alert(T("有 {0} 项框选素材没有可用的下载地址。", unmatched));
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
