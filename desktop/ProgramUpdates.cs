using Avalonia.Controls;
using Avalonia.Platform.Storage;
using static Ufd.Desktop.Design;

namespace Ufd.Desktop;

public partial class MainWindow
{
    private async Task UpdatePlan(bool prepare, string? file)
    {
        if (componentBusy || pluginBusy) return;
        var digest = prepare ? Str(componentPlan, "digest") : null;
        if (!prepare) componentPlan = null;
        componentBusy = true;
        DrawPlugins();
        try
        {
            componentPlan = await core.Call("program-update", new { action = prepare ? "prepare" : "check", file, digest });
            localManifest = file;
        }
        catch (IOException) when (file != null && !prepare)
        {
            Alert(T("程序清单无效或与当前平台不兼容。"), false);
        }
        finally
        {
            componentBusy = false;
            DrawPlugins();
        }
    }

    private async Task OpenUpdate()
    {
        var files = await StorageProvider.OpenFilePickerAsync(new FilePickerOpenOptions
        {
            Title = T("打开离线清单"), AllowMultiple = false,
            FileTypeFilter = [new FilePickerFileType("UFD · JSON") { Patterns = ["*.json"] }]
        });
        if (files.FirstOrDefault()?.TryGetLocalPath() is { } path) await UpdatePlan(false, path);
    }

    private void DrawComponents()
    {
        if (pluginStatus == null || pluginRows == null) return;
        pluginStatus.Text = componentBusy ? T("正在核对组件…") : T("程序更新") + "   ·   " +
            typeof(MainWindow).Assembly.GetName().Version?.ToString(3);
        var buttons = Actions(Button(T("查看更新"), () => Do(() => UpdatePlan(false,null)), "primary"),
            Button(T("打开离线清单"), () => Do(OpenUpdate), "surface"));
        pluginRows.Children.Add(Card(Stack(14, Text(T("只获取变动的组件"),18,Ink,true),
            Text(T("校验签名和各文件后，在数据目录内生成新的便携版。保留当前版本，不复制下载记录或自动运行程序。"),14,Muted), buttons),20));
        if (componentBusy)
        {
            pluginRows.Children.Add(Waiting(T("正在核对组件…")));
            return;
        }
        if (componentPlan == null) return;
        if (componentPlan["available"]?.GetValue<bool>() != true)
        {
            pluginRows.Children.Add(Card(Text(T("当前没有适用的程序补丁。"),14,Muted)));
            return;
        }
        var entries = componentPlan["changes"]!.AsArray();
        string size = Bytes(componentPlan["bytes"]!.GetValue<long>());
        string folderPath = ShellPath(Str(componentPlan,"folder"));
        var info = Stack(10, Text($"UFD {Str(componentPlan,"version")}   ·   r{Str(componentPlan,"revision")}",18,Ink,true),
            Text(T("已验签 · 变动 {0} / {1} 个文件 · {2}",entries.Count,Str(componentPlan,"count"),size),14,Teal),
            Text(string.Join("  ·  ",entries.Take(10).Select(n => n?.ToString())) + (entries.Count>10 ? " …" : ""),13,Muted));
        if (folderPath.Length != 0)
        {
            info.Children.Add(Text(folderPath,13,Muted));
            info.Children.Add(Actions(Button(T("打开目录"), () => Do(() => OpenFolder(folderPath)), "primary")));
        }
        else info.Children.Add(Actions(Button(localManifest == null ? T("下载更新") : T("生成便携版"),
            () => Do(() => UpdatePlan(true, localManifest)), "primary")));
        pluginRows.Children.Add(Card(info,20));
        RevealRows(pluginRows);
    }
}
