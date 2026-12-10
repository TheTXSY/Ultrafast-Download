using System.Text.Json.Nodes;
using Avalonia.Controls;
using static Ufd.Desktop.Design;

namespace Ufd.Desktop;

public partial class MainWindow
{
    private JsonNode? mediaSupport;
    private string? installingPack;
    private bool installerBusy => installingPack != null;
    private bool autoSupportAttempted;
    private string AutoSupportLabel => "需要时自动获取站点解析组件（约 " + Bytes(mediaSupport?["resolver_bytes"]?.GetValue<double>() ?? 0) + "）";
    private string installStep = "";
    private double installDone, installTotal;
    private event Action? InstallChanged;

    private bool Capability(string key) => mediaSupport?[key]?.GetValue<bool>() == true;

    private void UpdateInstallProgress(JsonNode value)
    {
        installStep = Str(value, "label");
        installDone = value["done"]?.GetValue<double>() ?? 0;
        installTotal = value["total"]?.GetValue<double>() ?? 0;
        InstallChanged?.Invoke();
    }

    private Control MediaInstallPanel(string pack = "resolver", string? retryUrl = null)
    {
        bool resolver = pack == "resolver";
        if (!Capability("installable"))
            return Text(Capability(resolver ? "resolver" : "processing") ? "已找到本机组件。" : "可从本机 PATH 或 UFD Files/components 使用可选组件。", 13, Muted);

        var hint = Text("", 13, Muted);
        var progress = new ProgressBar { Minimum = 0, Height = 4 };
        var enable = Button("", () => Do(() => InstallMedia(pack,retryUrl)), "primary");
        var cancel = Button("取消安装", () => Do(() => core.Call("cancel-media-install")), "flat");
        var panel = Stack(6, hint, progress, Actions(enable, cancel));
        void Refresh()
        {
            var portable = Capability("portable_" + pack);
            bool active = installingPack == pack;
            var size = Bytes(mediaSupport?[pack + "_bytes"]?.GetValue<double>() ?? 0);
            string label = portable ? (resolver ? "校验站点组件" : "校验转码组件") : resolver ? (retryUrl == null ? "扩展站点支持" : "启用并查找视频") : "转码与剪辑";
            enable.Content = label;
            Avalonia.Automation.AutomationProperties.SetName(enable, label);
            enable.IsVisible = !active;
            enable.IsEnabled = !installerBusy;
            progress.IsVisible = cancel.IsVisible = active;
            cancel.IsEnabled = active && installTotal > 0;
            progress.Maximum = Math.Max(1, installTotal);
            progress.Value = installDone;
            hint.Text = active ? (installTotal == 0 ? installStep : $"{installStep}　{Bytes(installDone)} / {Bytes(installTotal)}")
                : portable ? (resolver ? "站点兼容组件已就绪。" : "音视频转码与剪辑已就绪。")
                : resolver ? $"部分动态站点可用扩展解析，下载约 {size}。"
                : $"导出 MP3、精确剪辑或处理其他封装时可启用 FFmpeg，下载约 {size}。";
        }
        panel.AttachedToVisualTree += (_, _) => { InstallChanged += Refresh; Refresh(); };
        panel.DetachedFromVisualTree += (_, _) => InstallChanged -= Refresh;
        Refresh();
        return panel;
    }

    private async Task InstallMedia(string pack,string? retryUrl,bool announce = true)
    {
        if (installerBusy)
            throw new IOException("媒体组件正在安装，请稍后再试。");
        var previousPage = discovery;
        installingPack = pack;
        installStep = "正在检查已安装组件…";
        installDone = installTotal = 0;
        InstallChanged?.Invoke();
        try
        {
            mediaSupport = await core.Call("install-media", new { pack });
        }
        finally
        {
            installingPack = null;
            InstallChanged?.Invoke();
        }
        if (retryUrl != null && page == 1 && source == retryUrl && ReferenceEquals(discovery, previousPage))
            await Inspect(false, true, retryUrl);
        else if (announce)
            Alert(pack switch
            {
                "resolver" => "站点兼容组件已就绪。",
                "nvidia-vsr" => "NVIDIA 超分辨率组件已就绪。",
                _ => "音视频转码与剪辑已就绪。"
            }, false);
    }
}
