using System.Diagnostics;
using System.Text.Json.Nodes;
using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Threading;
using static Ufd.Desktop.Design;

namespace Ufd.Desktop;

public partial class MainWindow
{
    private JsonNode? mediaSupport;
    private InstallStatus? installation;
    private long installationId;
    private bool installerBusy => installation != null;
    private bool autoSupportAttempted;
    private string AutoSupportLabel => T("需要时自动获取站点解析组件（约 {0}）", Bytes(mediaSupport?["resolver_bytes"]?.GetValue<double>() ?? 0));
    private event Action? InstallChanged;

    private bool Capability(string key) => mediaSupport?[key]?.GetValue<bool>() == true;

    // One operation can span several pages. The elapsed clock belongs to the
    // installation, while the byte count belongs to the current phase only.
    internal sealed class InstallStatus(string pack, long run)
    {
        public string Pack => pack;
        public long Run => run;
        public bool Cancelling { get; set; }
        public bool CanCancel => !Cancelling && phase is "check" or "connect" or "download" or "unpack" or "scan";
        private string phase = "", file = "";
        private int index, count;
        private double done, total, sampleAt, sampleBytes, rate, lastByte;
        public double? Fraction => !Cancelling && total > 0 ? Math.Clamp(done / total, 0, 1) : null;
        public string Name => Pack switch
        {
            "resolver" => T("站点解析组件"),
            "nvidia-vsr" => T("NVIDIA RTX 超分辨率"),
            _ => T("转码与剪辑")
        };
        public string Stage => Cancelling ? T("正在取消…") : phase switch
        {
            "connect" => T("正在连接下载源…"),
            "download" => T("下载中"),
            "unpack" => T("解压并校验组件"),
            "scan" => T("安全检查 · {0}/{1}", index, count),
            "activate" or "ready" => T("正在启用组件…"),
            _ => T("正在检查已安装组件…"),
        };

        public bool Update(JsonNode value, double now)
        {
            if (value["run"]?.GetValue<long>() != Run || value["step"] is not { } step) return false;
            var next = Str(step, "phase");
            double bytes = next == "download" ? value["done"]!.GetValue<double>() : step["bytes"]?.GetValue<double>() ?? 0;
            total = next == "download" ? value["total"]!.GetValue<double>() : step["size"]?.GetValue<double>() ?? 0;
            if (phase != next || bytes < done)
            {
                sampleAt = lastByte = now;
                sampleBytes = bytes;
                rate = 0;
            }
            else if (bytes > done)
            {
                if (now - sampleAt >= .25)
                {
                    var speed = (bytes - sampleBytes) / (now - sampleAt);
                    rate = rate == 0 || now - lastByte >= 3 ? speed : .6 * rate + .4 * speed;
                    sampleAt = now;
                    sampleBytes = bytes;
                }
                lastByte = now;
            }
            done = bytes;
            phase = next;
            file = Str(step, "file");
            index = step["index"]?.GetValue<int>() ?? 0;
            count = step["count"]?.GetValue<int>() ?? 0;
            return true;
        }

        public string Detail(double now)
        {
            if (Cancelling) return "";
            if (Fraction is not { } fraction) return file;
            var amount = $"{Math.Floor(100 * fraction)}%   ·   {Bytes(done)} / {Bytes(total)}";
            if (phase == "unpack") return $"{amount}   ·   {file}";
            if (now - lastByte >= 5 && done < total)
                return $"{amount}   ·   " + T("{0} 秒未收到新数据", (int)(now - lastByte));
            return rate > 0 && now - lastByte < 3 ? $"{amount}   ·   {Bytes(rate)}/s" : amount;
        }

        public readonly Stopwatch Clock = Stopwatch.StartNew();
        public double Seconds => Clock.Elapsed.TotalSeconds;
    }

    private void UpdateInstallProgress(JsonNode value)
    {
        if (!closing && installation is { } current && current.Update(value, current.Seconds))
            InstallChanged?.Invoke();
    }

    private async Task CancelInstall(InstallStatus current)
    {
        if (current != installation || !current.CanCancel) return;
        current.Cancelling = true;
        InstallChanged?.Invoke();
        try { await core.Call("cancel-media-install", new { run = current.Run }); }
        catch
        {
            current.Cancelling = false;
            if (current == installation) InstallChanged?.Invoke();
            throw;
        }
    }

    // Separate from dismissible alerts so navigating, switching languages or
    // receiving a download notification cannot hide the active install.
    private void ShowInstall(InstallStatus current)
    {
        var title = Text("", 14, Teal, true);
        title.Name = "InstallStage";
        AutomationProperties.SetLiveSetting(title, AutomationLiveSetting.Polite);
        var detail = Text("", 12, Muted);
        detail.Name = "InstallDetail";
        var elapsed = Text("", 12, Muted);
        elapsed.Name = "InstallElapsed";
        var bar = new TransferBar { Height = 5, Name = "InstallProgress" };
        var cancel = Button("", () => Do(() => CancelInstall(current)), "surface");
        cancel.MinHeight = 34;
        cancel.Padding = new Thickness(11, 4);
        var heading = Columns("*,Auto", title, elapsed);
        var body = Stack(3, heading, detail, bar);
        var row = Columns("Auto,*,Auto", Activity(Teal), body, cancel);
        row.ColumnSpacing = 10;
        string? previous = null;
        bool? compact = null;
        string? language = null;
        void Refresh()
        {
            if (closing || current != installation) return;
            bool small = row.Bounds.Width is > 0 and < 620;
            var now = current.Seconds;
            if (small != compact || language != Language)
            {
                compact = small;
                language = Language;
                string label = T("取消安装");
                cancel.Content = small ? T("取消") : label;
                AutomationProperties.SetName(cancel, label);
                ToolTip.SetTip(cancel, label);
            }
            var phase = current.Stage;
            title.Text = small ? phase : $"{current.Name}   ·   {phase}";
            elapsed.Text = T("已用 {0}", TimeCut.Stamp(Math.Floor(now)));
            detail.Text = current.Detail(now);
            detail.IsVisible = detail.Text.Length > 0;
            cancel.IsEnabled = current.CanCancel;
            bar.IsVisible = current.Fraction.HasValue;
            bar.Set(current.Fraction ?? 0, 0, reduceMotion || previous != phase);
            previous = phase;
        }
        var clock = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(500) };
        clock.Tick += (_, _) => Refresh();
        row.SizeChanged += (_, _) => Refresh();
        row.DetachedFromVisualTree += (_, _) => { clock.Stop(); InstallChanged -= Refresh; };
        InstallChanged += Refresh;
        SetupHost.IsVisible = true;
        SetupHost.Child = row;
        Refresh();
        clock.Start();
        Reveal(row, 4);
    }

    private Control MediaInstallPanel(string pack = "resolver", string? retryUrl = null)
    {
        bool resolver = pack == "resolver";
        if (!Capability("installable"))
            return Text(Capability(resolver ? "resolver" : "processing") ? T("已找到本机组件。") : T("可从本机 PATH 或 UFD Files/components 使用可选组件。"), 13, Muted);

        var hint = Text("", 13, Muted);
        var progress = new TransferBar { Height = 5 };
        var enable = Button("", () => Do(() => InstallMedia(pack, retryUrl)), retryUrl == null ? "task" : "primary");
        var panel = Preference(Stack(6, hint, progress), enable, Language == DefaultLanguage ? 460 : 590);
        string? lastStage = null;
        void Refresh()
        {
            var portable = Capability("portable_" + pack);
            var active = installation?.Pack == pack ? installation : null;
            var size = Bytes(mediaSupport?[pack + "_bytes"]?.GetValue<double>() ?? 0);
            string label = portable ? (resolver ? T("校验站点组件") : T("校验转码组件")) : resolver ? (retryUrl == null ? T("扩展站点支持") : T("启用并查找视频")) : T("转码与剪辑");
            enable.Content = label;
            AutomationProperties.SetName(enable, label);
            enable.IsEnabled = !installerBusy;
            progress.IsVisible = active?.Fraction != null;
            progress.Set(active?.Fraction ?? 0, 0, reduceMotion || lastStage != active?.Stage);
            lastStage = active?.Stage;
            hint.Text = active != null ? (active.Fraction is { } part ? $"{active.Stage}   ·   {Math.Floor(100 * part)}%" : active.Stage)
                : portable ? (resolver ? T("站点兼容组件已就绪。") : T("音视频转码与剪辑已就绪。"))
                : resolver ? T("部分动态站点可用扩展解析，下载约 {0}。", size)
                : T("导出 MP3、精确剪辑或处理其他封装时可启用 FFmpeg，下载约 {0}。", size);
        }
        panel.AttachedToVisualTree += (_, _) => { InstallChanged += Refresh; Refresh(); };
        panel.DetachedFromVisualTree += (_, _) => InstallChanged -= Refresh;
        Refresh();
        return panel;
    }

    private async Task InstallMedia(string pack, string? retryUrl, bool announce = true)
    {
        if (installerBusy)
            throw new IOException(T("媒体组件正在安装，请稍后再试。"));
        var previousPage = discovery;
        var current = installation = new InstallStatus(pack, ++installationId);
        try
        {
            ShowInstall(current);
            InstallChanged?.Invoke();
            mediaSupport = await core.Call("install-media", new { pack, run = current.Run });
        }
        finally
        {
            installation = null;
            SetupHost.Child = null;
            SetupHost.IsVisible = false;
            InstallChanged?.Invoke();
        }
        if (retryUrl != null && page == 1 && source == retryUrl && ReferenceEquals(discovery, previousPage))
            await Inspect(false, true, retryUrl);
        else if (announce)
            Alert(pack switch
            {
                "resolver" => T("站点兼容组件已就绪。"),
                "nvidia-vsr" => T("NVIDIA 超分辨率组件已就绪。"),
                _ => T("音视频转码与剪辑已就绪。")
            }, false);
    }
}
