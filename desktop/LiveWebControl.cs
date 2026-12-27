using System.Drawing;
using System.Net;
using System.Runtime.InteropServices;
using System.Text.Json;
using System.Text.Json.Nodes;
using Avalonia.Controls;
using Avalonia.Platform;
using Avalonia.Threading;
using Microsoft.Web.WebView2.Core;

namespace Ufd.Desktop;

internal sealed partial class LiveWebControl : NativeControlHost
{
    private static readonly Lazy<string> PickerCode = new(() =>
        $"{Script("Ufd.PageAssets.js")}\n{Script("Ufd.VisualPicker.js")}");
    private readonly string pickerCode =
        $"globalThis.ufdEmbeddedPicker = true;\nglobalThis.ufdPickerMessages = {ExtensionMessages()};\n{PickerCode.Value}";
    internal string SiteRules { get; set; } = "[]";
    private readonly string data;
    private readonly Func<bool> allowLocal;
    private readonly TaskCompletionSource handleReady = new(TaskCreationOptions.RunContinuationsAsynchronously);
    private readonly Dictionary<string, string> attachments = new(StringComparer.Ordinal);
    private CoreWebView2Controller? controller;
    private Task? starting;
    private IntPtr native;
    private int world, revision;
    private ulong navigation;
    private bool disposed, resizeQueued;

    public LiveWebControl(WebProfiles profiles, Func<bool> allowLocal)
    {
        this.profiles = profiles;
        data = profiles.NewProfile();
        lifetime = profiles.Preferences.Lifetime;
        this.allowLocal = allowLocal;
        LayoutUpdated += (_, _) =>
        {
            if (resizeQueued || controller == null)
                return;
            resizeQueued = true;
            Dispatcher.UIThread.Post(() =>
            {
                resizeQueued = false;
                if (controller is { } view && GetClientRect(native, out var rect))
                {
                    var bounds = new Rectangle(0, 0, rect.Right, rect.Bottom);
                    if (view.Bounds != bounds)
                        view.Bounds = bounds;
                    view.IsVisible = IsEffectivelyVisible && bounds.Width > 0 && bounds.Height > 0;
                }
            }, DispatcherPriority.Background);
        };
    }

    public CoreWebView2? Web => controller?.CoreWebView2;
    public bool ReducedMotion { get; set; }
    public bool PickerReady => world != 0;
    public int Revision => revision;
    public event Action<string?>? Changed;
    public event Action? PickerLoaded;

    protected override IPlatformHandle CreateNativeControlCore(IPlatformHandle parent)
    {
        native = CreateWindowExW(0, "Static", "", 0x46000000, 0, 0, 1, 1, parent.Handle, 0, 0, 0);
        if (native == 0)
            throw new IOException(T("无法创建内嵌网页窗口。"));
        handleReady.TrySetResult();
        return new PlatformHandle(native, "HWND");
    }

    protected override void DestroyNativeControlCore(IPlatformHandle control)
    {
        CloseBrowser();
        if (native != 0)
            DestroyWindow(native);
        native = 0;
    }

    public async Task NavigateAsync(Uri uri)
    {
        if (!CanNavigate(uri.AbsoluteUri))
            throw new IOException(T("请输入可访问的 HTTP 或 HTTPS 网页。访问局域网须在设置中开启本次会话权限。"));
        try
        {
            await (starting ??= Start());
        }
        catch (WebView2RuntimeNotFoundException ex)
        {
            throw new IOException(T("系统未安装 Microsoft Edge WebView2 Runtime，安装后可在 UFD 内打开网页。"), ex);
        }
        catch
        {
            starting = null;
            throw;
        }
        if (!disposed)
            Web!.Navigate(uri.AbsoluteUri);
    }

    private async Task Start()
    {
        await handleReady.Task.WaitAsync(TimeSpan.FromSeconds(5));
        var environment = await CoreWebView2Environment.CreateAsync(userDataFolder: data);
        if (disposed)
            return;
        var options = environment.CreateCoreWebView2ControllerOptions();
        options.IsInPrivateModeEnabled = lifetime == WebLifetime.Temporary;
        var view = await environment.CreateCoreWebView2ControllerAsync(native, options);
        if (disposed)
        {
            view.Close();
            return;
        }
        controller = view;
        var exited = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        profiles.Track(exited.Task, data, lifetime);
        environment.BrowserProcessExited += (_, _) => exited.TrySetResult();
        if (GetClientRect(native, out var rect))
            view.Bounds = new Rectangle(0, 0, rect.Right, rect.Bottom);
        view.IsVisible = IsEffectivelyVisible;
        var web = view.CoreWebView2;
        if (!workspaceVisible) SetMemoryTarget(web, false);
        var settings = web.Settings;
        settings.IsWebMessageEnabled = false;
        settings.AreHostObjectsAllowed = false;
        settings.AreDefaultScriptDialogsEnabled = false;
        settings.AreDefaultContextMenusEnabled = false;
        settings.AreDevToolsEnabled = false;
        settings.IsStatusBarEnabled = false;
        settings.IsGeneralAutofillEnabled = false;
        settings.IsPasswordAutosaveEnabled = false;
        ConfigureWeb(web);
        await BindSignals(web);
        if (disposed)
            return;
        web.DownloadStarting += (_, e) =>
        {
            e.Cancel = true;
            e.Handled = true;
            var url = e.DownloadOperation.Uri;
            if (disposed || world == 0 || SigningIn || url.Length > 8192 || !CanNavigate(url) || LoginReturn(new Uri(url)))
            {
                Changed?.Invoke(T("当前附件没有可单独保存的网页地址。"));
                return;
            }
            if (attachments.Count == 24 && !attachments.ContainsKey(url))
                attachments.Remove(attachments.Keys.First());
            var name = Path.GetFileName(e.ResultFilePath);
            attachments[url] = (name ?? "").Trim();
            MaterialsChanged?.Invoke();
            Changed?.Invoke(T("网页附件已找到，可在「素材列表」中选择。"));
        };
        web.LaunchingExternalUriScheme += (_, e) => e.Cancel = true;
        web.NewWindowRequested += (_, e) =>
        {
            e.Handled = true;
            if (e.IsUserInitiated && CanNavigate(e.Uri))
                web.Navigate(e.Uri);
            else
            {
                Denied++;
                Changed?.Invoke(T("已拦截网页弹窗。"));
            }
        };
        web.NavigationStarting += (_, e) =>
        {
            if (!CanNavigate(e.Uri))
            {
                e.Cancel = true;
                Changed?.Invoke(T("当前地址无法在网页预览中打开。"));
                return;
            }
            navigation = e.NavigationId;
            Busy = true;
            Changed?.Invoke(T("正在载入网页…"));
        };
        web.SourceChanged += (_, e) =>
        {
            // An attachment navigation may start and be canceled without replacing the document.
            if (e.IsNewDocument)
            {
                ++revision;
                world = 0;
                attachments.Clear();
                Blocked = Denied = 0;
                PageChanged?.Invoke();
            }
            else if (world != 0 && !string.Equals(web.Source, pageSource, StringComparison.Ordinal))
            {
                ++revision;
                attachments.Clear();
                PageChanged?.Invoke();
                _ = ResetRoute();
            }
            pageSource = web.Source;
            var previousLogin = SigningIn;
            SigningIn = LoginReturn(Current);
            if (PickerReady && previousLogin != SigningIn)
                _ = ObserveAsync(workspaceVisible && !SigningIn);
            if (Uri.TryCreate(pageSource, UriKind.Absolute, out var location))
            {
                if (activeHost != location.IdnHost)
                    Paused = false;
                activeHost = location.IdnHost;
                ApplyProtection();
            }
            Changed?.Invoke(SigningIn ? T("登录回调期间暂停素材识别。") : null);
        };
        web.HistoryChanged += (_, _) => Changed?.Invoke(null);
        web.NavigationCompleted += async (_, e) =>
        {
            int ticket = revision;
            if (disposed || e.NavigationId != navigation || !CanNavigate(web.Source))
                return;
            Busy = false;
            if (!e.IsSuccess)
            {
                if (e.WebErrorStatus != CoreWebView2WebErrorStatus.OperationCanceled)
                    Changed?.Invoke(T("网页载入失败 · {0}", e.WebErrorStatus));
                return;
            }
            if (world != 0)
            {
                Changed?.Invoke(T("网页已打开"));
                return;
            }
            try
            {
                var frames = JsonNode.Parse(await web.CallDevToolsProtocolMethodAsync("Page.getFrameTree", "{}"));
                var frameId = frames?["frameTree"]?["frame"]?["id"]?.GetValue<string>();
                if (ticket != revision || disposed || frameId == null)
                    return;
                var context = JsonNode.Parse(await web.CallDevToolsProtocolMethodAsync("Page.createIsolatedWorld",
                    JsonSerializer.Serialize(new { frameId, worldName = "UFD materials" })))!["executionContextId"]!.GetValue<int>();
                if (ticket != revision || disposed)
                    return;
                bool initialMotion = ReducedMotion;
                await Evaluate(web, context, $"globalThis.ufdSiteRules = {SiteRules};\nglobalThis.ufdReducedMotion = {(initialMotion ? "true" : "false")};\n{pickerCode}");
                if (ticket == revision && !disposed)
                {
                    world = context;
                    if (initialMotion != ReducedMotion)
                        await SyncMotionAsync();
                    if (ticket != revision || disposed)
                        return;
                    if (!workspaceVisible || SigningIn)
                        await ObserveAsync(false);
                    if (disposed || ticket != revision)
                        return;
                    Changed?.Invoke(SigningIn ? T("登录回调期间暂停素材识别。") : T("网页已打开"));
                    PickerLoaded?.Invoke();
                    MaterialsChanged?.Invoke();
                }
            }
            catch (Exception error)
            {
                if (ticket == revision && !disposed)
                    Changed?.Invoke(T("网页已打开，框选暂不可用 · {0}", error.Message));
            }
        };
        web.ProcessFailed += (_, _) =>
        {
            ++revision;
            world = 0;
            Busy = false;
            attachments.Clear();
            PageChanged?.Invoke();
            Changed?.Invoke(T("网页进程已停止，可刷新或关闭预览后重试。"));
        };
    }

    public async Task SyncMotionAsync()
    {
        var web = Web;
        var context = world;
        if (web == null || context == 0)
            return;
        int ticket = revision;
        try
        {
            await Evaluate(web, context, $"globalThis.ufdLivePicker.setReducedMotion({(ReducedMotion ? "true" : "false")})");
        }
        catch (Exception) when (disposed || ticket != revision || context != world)
        {
            // The replacement document receives the latest preference before its toolbar is created.
        }
    }

    public async Task<JsonNode?> PickerAsync(string call)
    {
        var web = Web;
        var context = world;
        if (web == null || context == 0)
            throw new IOException(T("请等网页载入后再框选。"));
        int ticket = revision;
        var result = await Evaluate(web, context, $"globalThis.ufdLivePicker.{call}");
        if (disposed || ticket != revision)
            throw new IOException(T("网页已切换，请在当前画面重新选择。"));
        return result;
    }

    public async Task<JsonNode?> ReadMaterialsAsync(bool live = false)
    {
        if (SigningIn)
            return null;
        var found = attachments.Select(entry => new
        {
            url = entry.Key,
            kind = "file",
            name = entry.Value[..Math.Min(240, entry.Value.Length)]
        });
        var packet = await PickerAsync($"{(live ? "live" : "read")}({JsonSerializer.Serialize(found)})");
        if (SigningIn || !Uri.TryCreate(packet?["page"]?["url"]?.ToString(), UriKind.Absolute, out var source)
            || LoginReturn(source))
            return null;
        return packet;
    }

    private static async Task<JsonNode?> Evaluate(CoreWebView2 web, int contextId, string expression)
    {
        var parameters = JsonSerializer.Serialize(new { expression, contextId, returnByValue = true });
        var execution = JsonNode.Parse(await web.CallDevToolsProtocolMethodAsync("Runtime.evaluate", parameters));
        if (execution?["exceptionDetails"] is { } error)
            throw new IOException(error["exception"]?["description"]?.GetValue<string>()?.Split('\n')[0] ?? T("网页框选执行失败。"));
        return execution?["result"]?["value"];
    }

    private bool CanNavigate(string value)
    {
        if (!Uri.TryCreate(value, UriKind.Absolute, out var uri)
            || uri.Scheme is not ("http" or "https") || uri.UserInfo.Length > 0)
            return false;
        if (allowLocal())
            return true;
        if (uri.IsLoopback || uri.Host.EndsWith(".localhost", StringComparison.OrdinalIgnoreCase))
            return false;
        if (!IPAddress.TryParse(uri.IdnHost, out var address))
            return true;
        if (address.IsIPv4MappedToIPv6)
            address = address.MapToIPv4();
        var bytes = address.GetAddressBytes();
        return bytes.Length == 4
            ? bytes[0] is > 0 and < 224 and not (10 or 127)
                && !(bytes[0] == 169 && bytes[1] == 254)
                && !(bytes[0] == 172 && bytes[1] is >= 16 and <= 31)
                && !(bytes[0] == 192 && bytes[1] == 168)
            : !IPAddress.IPv6Any.Equals(address) && !IPAddress.IsLoopback(address)
                && !address.IsIPv6LinkLocal && !address.IsIPv6Multicast && !address.IsIPv6SiteLocal
                && (bytes[0] & 0xFE) != 0xFC;
    }

    // Keep page state and in-flight sign-in alive while the user reviews files.
    // This hint is optional on older WebView2 runtimes.
    private static void SetMemoryTarget(CoreWebView2 web, bool foreground)
    {
        try
        {
            web.MemoryUsageTargetLevel = foreground
                ? CoreWebView2MemoryUsageTargetLevel.Normal : CoreWebView2MemoryUsageTargetLevel.Low;
        }
        catch (Exception e) when (e is NotImplementedException or NotSupportedException or
            COMException or InvalidOperationException) { }
    }

    public void SetBrowserVisible(bool visible)
    {
        workspaceVisible = visible;
        if (controller is { } view)
        {
            SetMemoryTarget(view.CoreWebView2, visible);
            view.IsVisible = visible && IsEffectivelyVisible;
            if (PickerReady)
                _ = ObserveAsync(visible && !SigningIn);
        }
    }

    public void ParentMoved() => controller?.NotifyParentWindowPositionChanged();

    public void CloseBrowser()
    {
        if (disposed)
            return;
        disposed = true;
        if (receiver != null)
            receiver.DevToolsProtocolEventReceived -= OnSignal;
        ++revision;
        world = 0;
        controller?.Close();
        controller = null;
    }

    private static string Script(string name)
    {
        using var reader = new StreamReader(typeof(LiveWebControl).Assembly.GetManifestResourceStream(name)!);
        return reader.ReadToEnd();
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct NativeRect { public int Left, Top, Right, Bottom; }

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern IntPtr CreateWindowExW(int exStyle, string className, string title, int style, int x, int y,
        int width, int height, IntPtr parent, IntPtr menu, IntPtr instance, IntPtr parameter);
    [DllImport("user32.dll")]
    private static extern bool DestroyWindow(IntPtr window);
    [DllImport("user32.dll")]
    private static extern bool GetClientRect(IntPtr window, out NativeRect rectangle);
}
