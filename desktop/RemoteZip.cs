using System.Text.Json.Nodes;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Layout;
using static Ufd.Desktop.Design;

namespace Ufd.Desktop;

public partial class MainWindow
{
    private async Task BrowseZip(JsonNode asset)
    {
        var input = asset.DeepClone();
        string? pageUrl = WebAddress(source)?.AbsoluteUri;
        var window = ToolWindow(T("按需读取 ZIP"), 650, 520, true);
        var status = Text(T("正在读取目录…"), 13, Muted);
        var search = new TextBox { PlaceholderText = T("搜索压缩包内的文件"), IsEnabled = false };
        AutomationProperties.SetName(search, T("搜索压缩包内的文件"));
        var entries = new ComboBox { MaxDropDownHeight = 300, HorizontalAlignment = HorizontalAlignment.Stretch };
        AutomationProperties.SetName(entries, T("选择文件"));
        var details = Text("", 13, Muted);
        var rows = Array.Empty<JsonNode>();
        var visible = rows;
        bool closed = false;
        window.Closed += (_, _) => closed = true;
        var save = Button(T("下载所选"), () => { }, "primary");
        save.IsEnabled = false;
        void Choose()
        {
            int index = entries.SelectedIndex;
            save.IsEnabled = (uint)index < visible.Length;
            details.Text = !save.IsEnabled ? "" : Str(visible[index], "name") + "   ·   " +
                Bytes(visible[index]["size"]!.GetValue<long>());
        }
        void Filter()
        {
            visible = rows.Where(r => Str(r,"name").Contains(search.Text?.Trim() ?? "", StringComparison.OrdinalIgnoreCase)).ToArray();
            entries.ItemsSource = visible.Select(r => Str(r,"name")).ToArray();
            entries.SelectedIndex = visible.Length == 0 ? -1 : 0;
            status.Text = T("可按需提取 {0} 项", visible.Length);
            Choose();
        }
        save.Click += async (_, _) =>
        {
            if ((uint)entries.SelectedIndex >= visible.Length) return;
            var row = visible[entries.SelectedIndex];
            save.IsEnabled = search.IsEnabled = entries.IsEnabled = false;
            input["title"] = Str(row,"name").Split('/')[^1];
            input["bytes"] = row["size"]?.DeepClone();
            try
            {
                await core.Call("download", new { asset = input, page = pageUrl, local, zipMember = Str(row,"key"),
                    action = new { kind = "original" } });
                if (!closed) window.Close();
                Alert(T("已加入 {0} 项。", 1), false, true);
            }
            catch (Exception ex)
            {
                status.Text = EngineMessage(ex.Message);
                save.IsEnabled = search.IsEnabled = entries.IsEnabled = true;
            }
        };
        search.TextChanged += (_,_) => Filter();
        entries.SelectionChanged += (_,_) => Choose();
        SetToolContent(window, "folder", Stack(14, Text(Str(input,"title"),16,Ink,true),
            Text(T("只读取目录和选中的文件。仅列出支持的普通文件，解压后最多 32 MiB。"), 13, Muted),
            search, entries, details, status), save, T("关闭"));
        window.Opened += async (_,_) =>
        {
            try
            {
                var index = await core.Call("zip-list", new { asset = input, local });
                if (closed) return;
                rows = index!.AsArray().OfType<JsonNode>().ToArray();
                search.IsEnabled = true;
                Filter();
            }
            catch (Exception ex) { status.Text = EngineMessage(ex.Message); }
        };
        await window.ShowDialog(this);
    }
}
