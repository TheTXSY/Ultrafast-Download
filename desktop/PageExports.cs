using Avalonia.Controls;
using Avalonia.Platform.Storage;
using SkiaSharp;
using System.Text;
using static Ufd.Desktop.Design;

namespace Ufd.Desktop;

public partial class MainWindow
{
    private Button PageExports(LiveWebControl web)
    {
        var menu = Button(T("导出"), () => { }, "flat");
        menu.Content = MenuLabel(T("导出"));
        MenuItem Item(string label, Func<Task> export)
        {
            var item = new MenuItem { Header = label };
            item.Click += (_,_) => Do(export);
            return item;
        }
        menu.Flyout = new MenuFlyout { ItemsSource = new[] {
            Item(T("框内文字 · TXT"), () => SavePassage(web, false)),
            Item(T("框内文字 · PDF"), () => SavePassage(web, true)),
            Item(T("保存公开网页离线副本"), async () =>
            {
                var address = web.Current;
                if (address == null || web.SigningIn) throw new IOException(T("请等网页载入后再框选。"));
                string? destination = await PickFolder();
                if (destination == null || address != web.Current || web.SigningIn) return;
                Alert(T("正在保存公开网页…"), false);
                var result = await core.Call("mirror", new { url = address.AbsoluteUri, local, pages = 1, depth = 0, folder = destination });
                Alert(T("镜像已保存 · {0} 个文件 · {1} 项失败\n{2}", result?["saved"], result?["failed"], result?["index"]),
                    result?["failed"]?.GetValue<int>() > 0);
            })
        }};
        return menu;
    }

    private async Task SavePassage(LiveWebControl web, bool pdf)
    {
        if (web.SigningIn) throw new IOException(T("请等网页载入后再框选。"));
        var passage = (await web.PickerAsync("selectionText()"))?.GetValue<string>();
        if (string.IsNullOrWhiteSpace(passage) || passage.Length > 24000)
            throw new IOException(T("请在正文上框选较短的文字。"));
        var suffix = pdf ? ".pdf" : ".txt";
        var label = pdf ? T("框内文字 · PDF") : T("框内文字 · TXT");
        var where = await StorageProvider.SaveFilePickerAsync(new FilePickerSaveOptions
        {
            Title = label, SuggestedFileName = "UFD" + suffix, DefaultExtension = suffix[1..],
            FileTypeChoices = [new FilePickerFileType(label) { Patterns = ["*" + suffix] }]
        });
        if (where == null) return;
        if (!where.Name.EndsWith(suffix, StringComparison.OrdinalIgnoreCase))
            throw new IOException(T("文件名含有无效字符或过长"));
        // Recreate text only. No HTML, attachments, links or active PDF objects.
        byte[] bytes = pdf ? await Task.Run(() => PassagePdf(passage)) : Encoding.UTF8.GetBytes(passage);
        await using var output = await where.OpenWriteAsync();
        if (output.CanSeek) output.SetLength(0);
        await output.WriteAsync(bytes);
        await output.FlushAsync();
        Alert(T("框内文字已保存。"), false);
    }

    internal static byte[] PassagePdf(string passage)
    {
        using var stream = new MemoryStream();
        using var document = SKDocument.CreatePdf(stream) ?? throw new IOException(T("无法生成 PDF。"));
        using var face = SKTypeface.FromFamilyName("Microsoft YaHei UI");
        using var font = new SKFont(face, 12);
        using var ink = new SKPaint { Color = SKColor.Parse("#203739"), IsAntialias = true };
        SKCanvas? canvas = null;
        float y = 0;
        foreach (var paragraph in passage.Split('\n'))
        {
            int start = 0;
            while (start < paragraph.Length)
            {
                if (canvas == null || y > 790)
                {
                    if (canvas != null) document.EndPage();
                    canvas = document.BeginPage(595, 842);
                    y = 56;
                }
                int n = Math.Min(96, paragraph.Length - start);
                while (n > 1 && (char.IsHighSurrogate(paragraph[start + n - 1]) ||
                    font.MeasureText(paragraph.AsSpan(start, n)) > 500)) n--;
                canvas.DrawText(paragraph.Substring(start, n), 47, y, SKTextAlign.Left, font, ink);
                start += n;
                y += 19;
            }
            y += 7;
        }
        if (canvas != null) document.EndPage();
        document.Close();
        return stream.ToArray();
    }
}
