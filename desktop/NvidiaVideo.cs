using System.Runtime.InteropServices;
using System.Text.Json.Nodes;
using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Layout;
using static Ufd.Desktop.Design;

namespace Ufd.Desktop;

public partial class MainWindow
{
    private async Task SuperResolve(JobRow row)
    {
        if (row.Phase != "complete" || !File.Exists(row.File))
            throw new IOException(T("请先完成视频下载。"));
        if (installerBusy)
            throw new IOException(T("媒体组件正在安装，请稍后再试。"));
        var system = Environment.GetFolderPath(Environment.SpecialFolder.System);
        if (!File.Exists(Path.Combine(system, "nvcuda.dll")))
            throw new IOException(T("请先安装支持 RTX Video 的 NVIDIA 显卡驱动。"));

        var options = new NvidiaOptions(settings?["nvidia_vsr"]);
        bool needsEncoder = !Capability("nvidia_vsr");
        bool needsProbe = !Capability("nvidia_probe");
        double installBytes = (needsEncoder ? mediaSupport?["nvidia_vsr_bytes"]?.GetValue<double>() ?? 0 : 0)
            + (needsProbe ? mediaSupport?["processing_bytes"]?.GetValue<double>() ?? 0 : 0);
        var dialog = ToolWindow(T("NVIDIA RTX 超分辨率"), 625, 675, resizable: false);
        var start = Button(installBytes > 0 ? T("启用组件并开始") : T("开始超分"), () => dialog.Close(true), "primary");
        start.IsDefault = true;
        var cancel = Button(T("取消"), () => dialog.Close(false), "flat");
        var fileName = Text(Path.GetFileName(row.File), 16, Ink, true);
        fileName.MaxLines = 2;
        fileName.TextTrimming = Avalonia.Media.TextTrimming.CharacterEllipsis;
        ToolTip.SetTip(fileName, row.File);
        var form = Stack(14, fileName,
            Text(T("保留原片和音轨，另存为 MKV。输出保持画面比例，最高到 4K。"), 13, Muted),
            Divider(), options.View);
        if (installBytes > 0)
            form.Children.Add(Text(T("首次需要下载并校验 {0} 的可选组件。", Bytes(installBytes)), 13, Muted));
        var actions = Actions(cancel, start);
        actions.HorizontalAlignment = HorizontalAlignment.Right;
        SetToolContent(dialog, "chip", Card(form), actions, T("关闭窗口"));
        if (!await dialog.ShowDialog<bool>(this))
            return;

        if (needsEncoder || needsProbe)
        {
            Alert(T("正在准备 NVIDIA 超分辨率组件…"), false);
            CancelSetup.IsVisible = true;
            void ShowInstallProgress()
            {
                if (installingPack is null || !CancelSetup.IsVisible)
                    return;
                NoticeText.Text = installTotal > 0
                    ? $"{installStep} · {Bytes(installDone)} / {Bytes(installTotal)}"
                    : installStep;
            }
            InstallChanged += ShowInstallProgress;
            try
            {
                if (needsEncoder)
                    await InstallMedia("nvidia-vsr", null, announce: false);
                if (needsProbe)
                    await InstallMedia("processing", null, announce: false);
            }
            finally
            {
                InstallChanged -= ShowInstallProgress;
                CancelSetup.IsVisible = false;
            }
        }

        var action = options.Value();
        action["kind"] = "nvidia-vsr";
        await Download(new JsonObject
        {
            ["url"] = LocalFileUri(row.File).AbsoluteUri,
            ["title"] = Path.GetFileName(row.File),
            ["kind"] = "video"
        }, action);
        Alert(T("已加入 NVIDIA 超分辨率任务。"), false, true);
    }

    private Control NvidiaDefaults()
    {
        var options = new NvidiaOptions(settings?["nvidia_vsr"]);
        var save = BusyButton(T("保存 RTX 默认值"), T("正在保存…"), () => Save(new { nvidia_vsr = options.Value() }), "primary");
        save.HorizontalAlignment = HorizontalAlignment.Right;
        return Card(Stack(14, SectionTitle(T("NVIDIA RTX 超分辨率默认值"), "chip"),
            Text(T("打开单个视频的超分辨率时会自动带入这些值。"), 13, Muted),
            Divider(), options.View, Divider(), save));
    }

    private sealed class NvidiaOptions
    {
        private readonly ComboBox sizing, mode, model, quality;
        private readonly NumericUpDown width, height;
        public Control View { get; }

        public NvidiaOptions(JsonNode? defaults)
        {
            var size = defaults?["size"];
            int choice = Str(size, "kind") == "fit" ? 3 : Math.Clamp((size?["factor"]?.GetValue<int>() ?? 2) - 2, 0, 2);
            sizing = Options(T("输出尺寸"), ["2×", "3×", "4×", T("目标分辨率")], choice);
            width = new NumericUpDown { Minimum = 2, Maximum = 3840, Value = size?["width"]?.GetValue<int>() ?? 1920, Increment = 2, Width = 120 };
            height = new NumericUpDown { Minimum = 2, Maximum = 3840, Value = size?["height"]?.GetValue<int>() ?? 1080, Increment = 2, Width = 120 };
            AutomationProperties.SetName(width, T("目标宽度"));
            AutomationProperties.SetName(height, T("目标高度"));
            var dimensions = Row(8, width, Text("×"), height);
            dimensions.IsVisible = choice == 3;
            sizing.SelectionChanged += (_, _) => dimensions.IsVisible = sizing.SelectedIndex == 3;
            int speed = Str(defaults, "mode") switch { "lite" => 0, "boosted" => 2, _ => 1 };
            mode = Options(T("处理速度"), [T("轻量 · 限速 24 fps"), T("平衡 · 限速 60 fps"), T("Boosted · 无软件限速")], speed);
            model = Options(T("RTX 模型"), [T("质量 4（推荐）"), T("质量 3")], Str(defaults, "model") == "quality3" ? 1 : 0);
            quality = Options(T("编码画质"), [T("高画质"), T("更高画质")], Str(defaults, "quality") == "maximum" ? 1 : 0);
            var speedInfo = Stack(4, Text(T("处理速度"), 15),
                Text(T("速度上限只控制处理速度，沿用原片的帧时间。"), 12, Muted));
            speedInfo.VerticalAlignment = VerticalAlignment.Center;
            var sizeInput = Stack(8, sizing, dimensions);
            View = Stack(12, Preference(Text(T("输出尺寸"), 15), sizeInput),
                Preference(speedInfo, mode), Preference(Text(T("RTX 模型"), 15), model),
                Preference(Text(T("编码画质"), 15), quality));
        }

        public JsonObject Value() => new()
        {
            ["size"] = sizing.SelectedIndex == 3
                ? new JsonObject { ["kind"] = "fit", ["width"] = (int)(width.Value ?? 1920), ["height"] = (int)(height.Value ?? 1080) }
                : new JsonObject { ["kind"] = "scale", ["factor"] = sizing.SelectedIndex + 2 },
            ["mode"] = new[] { "lite", "balanced", "boosted" }[mode.SelectedIndex],
            ["model"] = model.SelectedIndex == 0 ? "quality4" : "quality3",
            ["quality"] = quality.SelectedIndex == 0 ? "high" : "maximum"
        };
    }

    private static ComboBox Options(string name, string[] choices, int selected)
    {
        var options = new ComboBox
        {
            ItemsSource = choices,
            SelectedIndex = selected,
            Width = 280,
            HorizontalAlignment = HorizontalAlignment.Stretch,
            MinHeight = 40
        };
        AutomationProperties.SetName(options, name);
        return options;
    }

    internal static bool RtxPlatform => OperatingSystem.IsWindows() && RuntimeInformation.ProcessArchitecture == Architecture.X64;

    internal static bool SupportsSuperResolution(string file) => RtxPlatform &&
        new[] { ".mp4", ".mov", ".mkv", ".webm" }.Contains(Path.GetExtension(file), StringComparer.OrdinalIgnoreCase);
}
