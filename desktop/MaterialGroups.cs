using System.Text.Json.Nodes;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Threading;
using static Ufd.Desktop.Design;

namespace Ufd.Desktop;

public partial class MainWindow
{
    private enum Section
    {
        Selected, Main, Audio, Subtitles, Pictures, Collection, Documents,
        Fonts, Graphics, Models, Data, Archives, Software, Source, Files, Related, Decoration
    }
    private static Section Role(JsonNode? asset)
    {
        if (IsDecoration(asset)) return Section.Decoration;
        var role = Str(asset?["context"], "role");
        return role switch
        {
            "related" => Section.Related,
            "collection" => Section.Collection,
            "subtitles" => Section.Subtitles,
            "cover" => Section.Pictures,
            "documents" => Section.Documents,
            "fonts" => Section.Fonts,
            "graphics" => Section.Graphics,
            "models" => Section.Models,
            "data" => Section.Data,
            "archives" => Section.Archives,
            "software" => Section.Software,
            "source" => Section.Source,
            _ when IsSidecar(asset) => Section.Subtitles,
            _ => Str(asset, "kind") switch
            {
                "video" or "playlist" => Section.Main,
                "audio" => Section.Audio,
                "image" => Section.Pictures,
                _ => Section.Files
            }
        };
    }

    private static string SectionName(Section group) => group switch
    {
        Section.Selected => T("网页选区"),
        Section.Main => T("主视频与清晰度"),
        Section.Audio => T("独立音轨"),
        Section.Subtitles => T("字幕"),
        Section.Pictures => T("封面与图片"),
        Section.Collection => T("分集与合集"),
        Section.Decoration => T("页面装饰"),
        Section.Related => T("推荐内容"),
        Section.Documents => T("文档与电子书"),
        Section.Fonts => T("字体"),
        Section.Graphics => T("设计与三维素材"),
        Section.Models => T("模型与权重"),
        Section.Data => T("数据集"),
        Section.Archives => T("压缩包与镜像"),
        Section.Software => T("软件与安装包"),
        Section.Source => T("源码与校验文件"),
        _ => T("其他文件")
    };

    private static bool MatchesMaterial(JsonNode? asset, string term)
    {
        if (term.Length == 0) return true;
        bool Contains(string value) => value.Contains(term, StringComparison.OrdinalIgnoreCase);
        return Contains(Str(asset, "title")) || Contains(Str(asset?["context"], "detail")) ||
            Contains(SectionName(Role(asset))) ||
            (WebAddress(Str(asset, "url")) is { } url && (Contains(url.Host) || Contains(url.AbsolutePath)));
    }

    private static Control GroupHeading(Section group, int size)
    {
        var label = Text(SectionName(group), 13, Teal, true);
        var count = Text(size.ToString(), 12, Muted);
        var rule = Divider();
        rule.VerticalAlignment = VerticalAlignment.Center;
        var row = Columns("Auto,Auto,*", label, count, rule);
        row.Margin = new Thickness(5, 13, 7, 4);
        row.ColumnSpacing = 7;
        return row;
    }

    private void FocusRow(int index)
    {
        var owner = assetRows;
        if (!checks.ContainsKey(index)) revealMaterial?.Invoke(index);
        Dispatcher.UIThread.Post(() =>
        {
            if (page != 1 || owner != assetRows || !checks.TryGetValue(index, out var row) || !row.IsEffectivelyVisible) return;
            row.BringIntoView();
            row.Focus();
            Reveal(row, 4, horizontal: true);
        }, DispatcherPriority.Loaded);
    }
}
