using System.Text.Json.Nodes;
using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Media;
using Avalonia.Media.Imaging;
using static Ufd.Desktop.Design;

namespace Ufd.Desktop;

public partial class MainWindow
{
    private async Task ShowMediaPreview(string title, Func<decimal, Task<JsonNode?>> request, string release)
    {
        if (!Capability("processing"))
            throw new IOException(T("请先在「设置 → 组件与连接」启用转码与剪辑组件。"));

        var dialog = new Window
        {
            Title = T("视频预览"),
            Width = 900,
            Height = 650,
            MinWidth = 480,
            MinHeight = 390,
            FontFamily = FontFamily,
            WindowStartupLocation = WindowStartupLocation.CenterOwner
        };
        dialog.Classes.Set("motion", !reduceMotion);
        var position = new NumericUpDown
        {
            Minimum = 0, Maximum = 0, Value = 0, Width = 126, Increment = .1m, FormatString = "0.###"
        };
        AutomationProperties.SetName(position, T("预览时间（秒）"));
        var status = Text("", 13, Muted);
        AutomationProperties.SetLiveSetting(status, AutomationLiveSetting.Polite);
        var frame = new Image { MaxHeight = 460, Stretch = Stretch.Uniform };
        var original = new Image { MaxHeight = 460, Stretch = Stretch.Uniform };
        AutomationProperties.SetName(frame, T("预览画面"));
        AutomationProperties.SetName(original, T("原片画面"));
        var sourcePanel = Stack(5, Text(T("原片"), 13, Muted, true), original);
        var processedLabel = Text(T("超分结果"), 13, Muted, true);
        var frames = Stack(0);
        frames.Children.Add(frame);
        var read = Button(T("查看此帧"), () => { }, "primary");
        var close = Button(T("关闭预览"), () => dialog.Close(), "flat");
        var timeLabel = Text(T("时间（秒）"));
        var partial = false;
        var closed = false;
        var comparing = false;
        Task? loading = null;
        void ShowBitmap(Image image, JsonNode? value)
        {
            var previous = image.Source as Bitmap;
            if (value is null)
                image.Source = null;
            else
            {
                using var stream = new MemoryStream(Convert.FromBase64String(value.GetValue<string>()));
                image.Source = new Bitmap(stream);
            }
            previous?.Dispose();
        }
        async Task Load()
        {
            read.IsEnabled = false;
            position.IsEnabled = false;
            status.Text = T("正在读取画面…");
            try
            {
                var result = await request(position.Value ?? 0) ?? throw new IOException(T("预览没有返回画面。"));
                if (closed)
                    return;
                partial = result["partial"]?.GetValue<bool>() == true;
                timeLabel.IsVisible = position.IsVisible = read.IsVisible = !partial;
                var duration = result["duration"]!.GetValue<decimal>();
                position.Maximum = duration;
                if (result["position"] is { } actual)
                    position.Value = actual.GetValue<decimal>();
                ShowBitmap(frame, result["frame"]);
                if (result["original"] is { } source)
                {
                    ShowBitmap(original, source);
                    if (!comparing)
                    {
                        frames.Children.Clear();
                        frames.Children.Add(AdaptivePair(sourcePanel, Stack(5, processedLabel, frame), 640));
                        comparing = true;
                    }
                }
                status.Text = partial ? T("开头画面 · 已限量载入") : T("时长 {0:0.###} 秒", duration);
            }
            catch (Exception error)
            {
                if (!closed)
                    status.Text = error.Message;
            }
            finally
            {
                read.IsEnabled = !partial;
                position.IsEnabled = !partial;
            }
        }
        read.Click += (_, _) => loading = Load();
        dialog.Opened += (_, _) => loading = Load();
        dialog.Closed += (_, _) => closed = true;
        dialog.Content = new ScrollViewer
        {
            Content = new Border
            {
                Padding = new Thickness(22),
                Child = Stack(12, Text(title, 17, Ink, true),
                    Actions(timeLabel, position, read, close), status, frames)
            }
        };
        try { await dialog.ShowDialog(this); }
        finally
        {
            if (loading is not null)
                await loading;
            ShowBitmap(frame, null);
            ShowBitmap(original, null);
            if (!closing)
                await core.Call(release);
        }
    }
}
