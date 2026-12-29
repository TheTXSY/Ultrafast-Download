using System.Text.Json;
using System.Text.Json.Nodes;
using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Layout;
using static Ufd.Desktop.Design;

namespace Ufd.Desktop;

public partial class MainWindow
{
    // Save only a small allowlist. Never serialize the browser response, session,
    // arbitrary JSON context, local paths, cookies, failed requests or live task IDs.
    private sealed record Reference(string Url, string Kind, string Title, string? Digest, string? Audio)
    {
        internal static bool Stable(string? address) => address is { Length: > 0 and <= 4096 } &&
            Uri.TryCreate(address, UriKind.Absolute, out var u) && u.Scheme == "https" &&
            u.UserInfo.Length == 0 && u.Query.Length == 0 && u.Fragment.Length == 0 &&
            !u.IsLoopback && !address.Contains('\\') && !address.Any(char.IsControl);

        internal bool Valid => Stable(Url) && (Audio == null || Stable(Audio)) &&
            Kind is "audio" or "video" or "playlist" or "image" or "file" &&
            Title is { Length: > 0 and <= 512 } &&
            (Digest == null || Digest.Length == 64 && Digest.All(Uri.IsHexDigit));

        internal static Reference? Capture(JsonNode? node)
        {
            if (node == null) return null;
            var r = new Reference(Str(node, "url"), Str(node, "kind"), Str(node, "title"),
                node["sha256"]?.ToString(), node["companion_audio"]?.ToString());
            return r.Valid ? r : null;
        }

        internal JsonNode Asset() => new JsonObject {
            ["kind"] = Kind, ["url"] = Url, ["title"] = Title, ["sha256"] = Digest, ["companion_audio"] = Audio
        };
    }

    private sealed record Crop(int Part, int[]? Rect, int Start, int End, int Count, int Page)
    {
        internal Selection Restore()
        {
            if (Part < 0 || Page < 0 || Start < 0 || End < Start || Count < 0 ||
                Rect != null && Rect is not [>= 0, >= 0, > 0, > 0]) throw InvalidProject();
            return new(Part, Rect == null ? null : new PixelRect(Rect[0], Rect[1], Rect[2], Rect[3]), Start, End, Count, Page);
        }
    }

    private sealed record Pick(Reference Source, string? Page, string Name, string Folder,
        string Format, TimeCut[] Cuts, Reference? Subtitle, Crop? Excerpt, int Queued)
    {
        internal static Pick? Capture(MaterialSet item)
        {
            var source = Reference.Capture(item.Asset);
            var sub = Reference.Capture(item.Subtitle);
            if (source == null || item.Origin != null && !Reference.Stable(item.Origin) ||
                item.Format == "subtitles" && item.Subtitle != null && sub == null)
                return null;
            var crop = item.Excerpt is { } excerpt ? new Crop(excerpt.Part,
                excerpt.Area is { } rect ? [rect.X, rect.Y, rect.Width, rect.Height] : null,
                excerpt.Start, excerpt.End, excerpt.Characters, excerpt.Page) : null;
            return new(source, item.Origin, item.Name, item.Collection, item.Format,
                item.Cuts, sub, crop, item.QueuedCuts);
        }

        internal MaterialSet Restore()
        {
            if (Source?.Valid != true || Page != null && !Reference.Stable(Page) || Subtitle?.Valid == false ||
                Name is not { Length: <= 110 } || Folder is not { Length: <= 64 } ||
                Format is not ("original" or "original-audio" or "audio" or "video" or "subtitles" or "frame" or "gif" or "text" or "picture") ||
                Queued is < 0 or > CutList.Limit || Cuts is not { Length: <= CutList.Limit } ||
                Cuts.Any(c => !(c.Start >= 0 && c.End > c.Start && c.End <= 86400)) ||
                Excerpt != null && (Source.Digest == null || Cuts.Length > 0))
                throw InvalidProject();
            return new MaterialSet(Source.Asset(), Page, []) {
                Format = Format, Name = Name, Collection = Folder, Cuts = Cuts, QueuedCuts = Queued,
                Subtitle = Subtitle?.Asset(), Excerpt = Excerpt?.Restore()
            };
        }
    }

    private sealed record Project(int Version, Pick[] Items);
    private const int ProjectLimit = 2 * 1024 * 1024;
    private static InvalidDataException InvalidProject() => new(T("无法读取这个工作空间，请检查文件和版本。"));
    private string ProjectDirectory => Path.Combine(root, "Workspaces");
    private string projectTitle = "";

    private void CheckProjectDirectory()
    {
        if (Directory.Exists(ProjectDirectory) && File.GetAttributes(ProjectDirectory).HasFlag(FileAttributes.ReparsePoint))
            throw InvalidProject();
    }

    private void SaveProject(string title)
    {
        title = title.Trim();
        if (title.Length is 0 or > 50 || title.Any(c => char.IsControl(c) || "<>:\"/\\|?*".Contains(c)) || title is "." or "..")
            throw new InvalidDataException(T("请输入有效的项目名。"));
        var selected = basket.Where(item => item.Selected).ToArray();
        var items = selected.Select(Pick.Capture).OfType<Pick>().ToArray();
        if (items.Length == 0) throw new InvalidDataException(T("没有可保存的公开链接。"));
        var bytes = JsonSerializer.SerializeToUtf8Bytes(new Project(1, items));
        if (bytes.Length > ProjectLimit) throw new InvalidDataException(T("工作空间太大，请减少勾选项。"));
        Directory.CreateDirectory(ProjectDirectory);
        CheckProjectDirectory();
        // Immutable snapshots let users recover earlier edits, including after a crash.
        var file = Path.Combine(ProjectDirectory, $"{DateTime.Now:yyyyMMdd-HHmmss-fff} · {title}.json");
        string temp = Path.Combine(ProjectDirectory, Guid.NewGuid().ToString("N") + ".tmp");
        var output = new FileStream(temp, FileMode.CreateNew, FileAccess.Write, FileShare.None);
        try
        {
            using (output)
            {
                output.Write(bytes);
                output.Flush(true);
            }
            File.Move(temp, file);
        }
        catch
        {
            File.Delete(temp);
            throw;
        }
        projectTitle = title;
        Alert(T("已保存 {0} 项，跳过 {1} 项。", items.Length, selected.Length - items.Length), false);
    }

    private void LoadProject(string name)
    {
        CheckProjectDirectory();
        if (Path.GetFileName(name) != name || !name.EndsWith(".json", StringComparison.Ordinal)) throw InvalidProject();
        var file = Path.Combine(ProjectDirectory, name);
        if (File.GetAttributes(file).HasFlag(FileAttributes.ReparsePoint)) throw InvalidProject();
        using var input = File.OpenRead(file);
        if (input.Length > ProjectLimit) throw InvalidProject();
        var bytes = new byte[(int)input.Length];
        input.ReadExactly(bytes);
        Project? project;
        try { project = JsonSerializer.Deserialize<Project>(bytes); }
        catch (JsonException) { throw InvalidProject(); }
        if (project is not { Version: 1, Items.Length: > 0 and <= BasketLimit }) throw InvalidProject();
        var restored = project.Items.Select(p => p?.Restore() ?? throw InvalidProject()).ToArray();
        if (basket.Count + restored.Count(p => !basket.Any(b => b.SameAs(p))) > BasketLimit)
            throw new InvalidDataException(T("素材篮空间不足，现有素材已保留。"));
        int count = restored.Count(p => StoreMaterial(p));
        var parts = Path.GetFileNameWithoutExtension(name).Split(" · ", 2);
        projectTitle = parts[^1];
        ShowBasket(true);
        Alert(T("已恢复 {0} 项，跳过 {1} 个重复项。", count, restored.Length - count), false);
    }

    private sealed record VersionEntry(string FileName)
    {
        public override string ToString()
        {
            var parts = Path.GetFileNameWithoutExtension(FileName).Split(" · ", 2);
            return parts.Length == 2 && DateTime.TryParseExact(parts[0], "yyyyMMdd-HHmmss-fff",
                System.Globalization.CultureInfo.InvariantCulture, System.Globalization.DateTimeStyles.None, out var date)
                ? $"{parts[1]}     ·     {date:g}" : parts[^1];
        }
    }

    private Control WorkspaceTools()
    {
        var name = new TextBox { PlaceholderText = T("项目名称"), MaxLength = 50, Text = projectTitle };
        AutomationProperties.SetName(name,T("项目名称"));
        var files = new ComboBox { HorizontalAlignment = HorizontalAlignment.Stretch, MaxDropDownHeight = 250,
            PlaceholderText = T("本地快照") };
        AutomationProperties.SetName(files,T("本地快照"));
        var restore = Button(T("合并到素材篮"), () => Do(() => {
            if (!savingBasket && files.SelectedItem is VersionEntry snapshot) LoadProject(snapshot.FileName);
            return Task.CompletedTask;
        }), "task");
        void Refresh()
        {
            CheckProjectDirectory();
            var snapshots = Directory.Exists(ProjectDirectory) ? Directory.EnumerateFiles(ProjectDirectory, "*.json")
                .Select(f => Path.GetFileName(f)).OrderDescending(StringComparer.Ordinal).Take(100).ToArray() : [];
            files.ItemsSource = snapshots.Select(f => new VersionEntry(f)).ToArray();
            files.SelectedIndex = snapshots.Length > 0 ? 0 : -1;
            restore.IsEnabled = snapshots.Length > 0;
        }
        var save = Button(T("保存所选"), () => Do(() => {
            if (!savingBasket) { SaveProject(name.Text ?? ""); Refresh(); }
            return Task.CompletedTask;
        }), "task");
        var panel = Stack(9, Columns("*,Auto", name, save), Columns("*,Auto", files, restore),
            Text(T("只保存所选的 HTTPS 链接、来源与编辑设置。带查询参数、登录信息或本地路径的素材会跳过。"),12,Muted));
        panel.IsVisible = false;
        var toggle = Button(T("工作空间"), () => Do(() => {
            if (!panel.IsVisible) Refresh();
            panel.IsVisible = !panel.IsVisible;
            if (panel.IsVisible) { Reveal(panel, 5); name.Focus(); }
            return Task.CompletedTask;
        }), "flat");
        toggle.Content = Row(7, Icon("folder"), Text(T("工作空间"), 14, Teal, true), Icon("chevron",Teal,13));
        var card = Card(Stack(6,toggle,panel), 10);
        card.IsEnabled = !savingBasket;
        return card;
    }
}
