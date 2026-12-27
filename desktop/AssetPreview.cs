using System.Text.Json.Nodes;
using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Media.Imaging;
using SkiaSharp;
using static Ufd.Desktop.Design;

namespace Ufd.Desktop;

public partial class MainWindow
{
    private static bool CanFocusDocument(JsonNode asset)
    {
        if (Str(asset, "kind") is not ("image" or "file")
            || !Uri.TryCreate(Str(asset, "url"), UriKind.Absolute, out var url)
            || url.Scheme is not ("http" or "https" or "file")
            || IsSidecar(asset)) return false;
        string path = Uri.UnescapeDataString(url.AbsolutePath);
        if (MaterialTypes.StaticKind(path) != null || MaterialTypes.StaticKind(Str(asset, "title")) != null)
            return true;
        return !url.IsFile && Str(asset, "kind") == "image"
            && Path.GetExtension(path).ToLowerInvariant() is "" or ".ashx" or ".php" or ".aspx" or ".cgi" or ".do";
    }

    // No WebView, document host or script engine here. The core checks a complete,
    // bounded copy. The renderer receives a still raster or a plain string only.
    private static bool CanSample(JsonNode asset)
    {
        if (WebAddress(Str(asset, "url")) is not { } url ||
            asset["bytes"]?.GetValue<long>() > 4L * 1024 * 1024) return false;
        string ext = Path.GetExtension(url.AbsolutePath).ToLowerInvariant();
        if (Str(asset, "kind") == "image")
            return ext is "" or ".jpg" or ".jpeg" or ".jfif" or ".png" or ".apng" or ".avif"
                or ".bmp" or ".webp" or ".gif" or ".php" or ".ashx";
        return Str(asset, "kind") == "file" && (Text(ext) || Text(Path.GetExtension(Str(asset, "title")).ToLowerInvariant()));

        static bool Text(string extension) => extension is ".txt" or ".md" or ".csv" or ".tsv" or ".log"
            or ".rst" or ".yaml" or ".yml" or ".toml" or ".json" or ".jsonl" or ".ndjson"
            or ".xml" or ".geojson" or ".sha256" or ".sha512" or ".rs" or ".css" or ".diff";
    }

    private static (Bitmap Image, int Width, int Height) SampleBitmap(string encoded, int maxEdge = 1600)
    {
        byte[] data = Convert.FromBase64String(encoded);
        using var source = new MemoryStream(data, writable: false);
        int w, h;
        using (var codec = SKCodec.Create(source))
        {
            if (codec == null) throw new InvalidDataException(T("不支持预览这种素材"));
            w = codec.Info.Width;
            h = codec.Info.Height;
            if (w is <= 0 or > 8192 || h is <= 0 or > 8192 || w * (long)h > 16_000_000)
                throw new InvalidDataException(T("图片尺寸过大，请保存原文件查看。"));
        }
        using var stream = new MemoryStream(data, writable: false);
        int scaled = Math.Max(1, (int)(w * Math.Min(1.0, (double)maxEdge / Math.Max(w, h))));
        var picture = Bitmap.DecodeToWidth(stream, scaled);
        return (picture, w, h);
    }

    private async Task PreviewAsset(MaterialSet item)
    {
        var dialog = ToolWindow(T("素材预览"), 780, 580, resizable: true);
        var preview = new ContentControl { HorizontalContentAlignment = HorizontalAlignment.Stretch,
            VerticalContentAlignment = VerticalAlignment.Center, Content = Waiting(T("正在载入…")) };
        var picture = new Image { Stretch = Stretch.Uniform };
        var status = Text(T("预览前将检查文件，最多读取 4 MiB。"), 13, Muted);
        var title = Text(item.Title, 16, Ink, true);
        title.MaxLines = 2;
        title.TextTrimming = TextTrimming.CharacterEllipsis;
        var caption = new SelectableTextBlock { FontSize = 15, LineHeight = 24, Foreground = Ink, TextWrapping = TextWrapping.Wrap };
        AutomationProperties.SetName(caption, T("文本预览"));
        AutomationProperties.SetName(picture, T("图片预览"));
        AutomationProperties.SetLiveSetting(status, AutomationLiveSetting.Polite);
        var close = Button(T("关闭预览"), () => dialog.Close(), "task");
        var body = Card(Stack(12, title, preview), 16);
        void Fit() => picture.Height = Math.Max(128, dialog.ClientSize.Height - 196);
        Fit();
        dialog.SizeChanged += (_, _) => Fit();
        SetToolContent(dialog, "preview", body, Columns("*,Auto", status, close), T("关闭"));
        long visit = ++nextVisit;
        bool closed = false;
        Bitmap? current = null;
        dialog.Closed += (_, _) => closed = true;
        dialog.Opened += async (_, _) =>
        {
            try
            {
                var result = await core.Call("focus-sample", new { visit, asset = item.Asset, page = item.Origin, local });
                if (closed || result == null) return;
                if (result["image"] is { } bytes)
                {
                    var sample = await Task.Run(() => SampleBitmap(bytes.GetValue<string>()));
                    if (closed) { sample.Image.Dispose(); return; }
                    current = sample.Image;
                    picture.Source = current;
                    preview.Content = picture;
                    status.Text = $"{sample.Width} × {sample.Height}   ·   {T("图片预览")}";
                }
                else
                {
                    caption.Text = Str(result, "text");
                    preview.Content = caption;
                    status.Text = result["truncated"]?.GetValue<bool>() == true
                        ? T("仅预览前 8192 个字符。") : T("文本预览");
                }
            }
            catch (Exception error)
            {
                if (closed) return;
                preview.Content = Text(EngineMessage(error.Message), 14, Muted);
                status.Text = T("没有生成预览。");
            }
        };
        try { await dialog.ShowDialog(this); }
        finally
        {
            closed = true;
            picture.Source = null;
            current?.Dispose();
            if (!closing) await core.Call("focus-close", new { visit });
        }
    }
}
