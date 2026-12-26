using System.Text.Json;
using Microsoft.Web.WebView2.Core;

namespace Ufd.Desktop;

internal sealed partial class LiveWebControl
{
    private readonly WebProfiles profiles;
    private readonly WebLifetime lifetime;
    private string pageSource = "", activeHost = "";
    private WebFilters filters = new(null);
    private bool intercepting;
    private bool workspaceVisible = true;
    private CoreWebView2DevToolsProtocolEventReceiver? receiver;
    public event Action? MaterialsChanged;
    public event Action? PageChanged;
    public bool Busy { get; private set; }
    public bool Paused { get; private set; }
    public bool HasFilters => filters.Available;
    public bool Filtering => intercepting;
    public bool TrackingSupported { get; private set; } = true;
    public int Blocked { get; private set; }
    public int Denied { get; private set; }
    public Uri? Current => Uri.TryCreate(pageSource, UriKind.Absolute, out var site)
        && site.Scheme is "http" or "https" ? site : null;

    internal static bool LoginReturn(Uri? address)
    {
        if (address == null)
            return false;
        var fields = System.Web.HttpUtility.ParseQueryString(address.Query);
        var fragment = System.Web.HttpUtility.ParseQueryString(address.Fragment.TrimStart('#'));
        return fields["code"] != null && fields["state"] != null ||
            fragment["code"] != null && fragment["state"] != null ||
            new[] { "access_token", "id_token", "refresh_token", "oauth_verifier", "SAMLResponse" }
                .Any(key => fields[key] != null || fragment[key] != null);
    }
    public bool SigningIn { get; private set; }

    public void Zoom(double change)
    {
        if (controller is { } view)
            view.ZoomFactor = change == 0 ? 1 : Math.Clamp(view.ZoomFactor + change, .5, 2.5);
    }

    private void ConfigureWeb(CoreWebView2 web)
    {
        web.PermissionRequested += (_, e) =>
        {
            e.State = CoreWebView2PermissionState.Deny;
            e.SavesInProfile = false;
            ++Denied;
            Changed?.Invoke(T("已拒绝网页权限请求 · {0}", e.PermissionKind));
        };
        web.WebResourceRequested += (_, request) =>
        {
            if (!intercepting || request.ResourceContext == CoreWebView2WebResourceContext.Document
                || !Uri.TryCreate(request.Request.Uri, UriKind.Absolute, out var uri)
                || uri.Scheme is not ("http" or "https") || uri.IdnHost == activeHost
                || !filters.Matches(uri.IdnHost, profiles.Preferences.Strength))
                return;
            request.Response = web.Environment.CreateWebResourceResponse(null, 403, "Filtered", "Cache-Control: no-store");
            ++Blocked;
            if (Blocked == 1 || Blocked % 10 == 0)
                Changed?.Invoke(null);
        };
        ApplyProtection();
    }

    public void SetFilters(WebFilters next)
    {
        filters = next;
        ApplyProtection();
        Changed?.Invoke(null);
    }

    public void PauseFiltering()
    {
        Paused = !Paused;
        ApplyProtection();
        Changed?.Invoke(null);
    }

    public void ApplyProtection()
    {
        if (Web is not { } web)
            return;
        try
        {
            web.Profile.PreferredTrackingPreventionLevel = profiles.Preferences.Privacy switch
            {
                0 => CoreWebView2TrackingPreventionLevel.Basic,
                2 => CoreWebView2TrackingPreventionLevel.Strict,
                _ => CoreWebView2TrackingPreventionLevel.Balanced
            };
        }
        catch (NotImplementedException) { TrackingSupported = false; }
        bool enable = !Paused && filters.Available && (Current is { } site
            ? profiles.Preferences.Override(site) ?? profiles.Preferences.Filtering
            : profiles.Preferences.Filtering);
        if (enable == intercepting)
            return;
        const CoreWebView2WebResourceContext all = CoreWebView2WebResourceContext.All;
        const CoreWebView2WebResourceRequestSourceKinds sources = CoreWebView2WebResourceRequestSourceKinds.All;
        if (enable)
            web.AddWebResourceRequestedFilter("*", all, sources);
        else
            web.RemoveWebResourceRequestedFilter("*", all, sources);
        intercepting = enable;
    }

    public async Task ClearSiteAsync(bool all)
    {
        if (Web is not { } web || Current is not { } site)
            return;
        string origin = site.GetLeftPart(UriPartial.Authority);
        web.Stop();
        if (all)
            await web.Profile.ClearBrowsingDataAsync();
        else
        {
            // Use the browser storage API. Do not enumerate or export the cookie jar.
            await web.CallDevToolsProtocolMethodAsync("Storage.clearDataForOrigin",
                JsonSerializer.Serialize(new {origin, storageTypes = "all"}));
        }
        if (!disposed && Current?.GetLeftPart(UriPartial.Authority) == origin)
            web.Navigate(origin);
    }

    private async Task BindSignals(CoreWebView2 web)
    {
        // The page has no host objects, web messages, or binding in its own execution world.
        try
        {
            await web.CallDevToolsProtocolMethodAsync("Runtime.enable", "{}");
            await web.CallDevToolsProtocolMethodAsync("Runtime.addBinding",
                """{"name":"ufdAssetsChanged","executionContextName":"UFD materials"}""");
            if (disposed)
                return;
            receiver = web.GetDevToolsProtocolEventReceiver("Runtime.bindingCalled");
            receiver.DevToolsProtocolEventReceived += OnSignal;
        }
        catch (Exception) when (!disposed)
        {
            Changed?.Invoke(T("实时识别暂不可用，仍可手动打开素材列表。"));
        }
    }

    private void OnSignal(object? sender, CoreWebView2DevToolsProtocolEventReceivedEventArgs e)
    {
        if (disposed || world == 0 || SigningIn || !workspaceVisible || e.ParameterObjectAsJson.Length > 256)
            return;
        using var data = JsonDocument.Parse(e.ParameterObjectAsJson);
        var item = data.RootElement;
        if (item.GetProperty("executionContextId").GetInt32() == world &&
            item.GetProperty("name").GetString() == "ufdAssetsChanged")
            MaterialsChanged?.Invoke();
    }

    private async Task ResetRoute()
    {
        try
        {
            await PickerAsync("resetPage()");
            MaterialsChanged?.Invoke();
        }
        catch (Exception) when (disposed || !PickerReady) { }
        catch (Exception) { Changed?.Invoke(T("请刷新页面后重新识别。")); }
    }

    private async Task ObserveAsync(bool visible)
    {
        try { await PickerAsync(visible ? "observe(true)" : "observe(false)"); }
        catch (Exception) when (disposed || !PickerReady) { }
        catch (Exception) { Changed?.Invoke(T("实时识别暂不可用，仍可手动打开素材列表。")); }
    }
}
