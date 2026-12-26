using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;

namespace Ufd.Desktop;

internal enum WebLifetime { Temporary, Session, Remember }

internal sealed class WebPreferences
{
    public WebLifetime Lifetime { get; set; }
    public int Privacy { get; set; } = 1;
    public int Strength { get; set; } = 2;
    public bool Filtering { get; set; } = true;
    public Dictionary<string, bool> Sites { get; set; } = [];

    private static string Site(Uri url) => Convert.ToHexString(
        SHA256.HashData(Encoding.UTF8.GetBytes(url.IdnHost.ToLowerInvariant())));

    public bool? Override(Uri url) => Sites.TryGetValue(Site(url), out var enabled) ? enabled : null;

    public void Override(Uri url, bool? enabled)
    {
        if (enabled == null)
            Sites.Remove(Site(url));
        else
        {
            if (Sites.Count >= 256 && !Sites.ContainsKey(Site(url)))
                Sites.Remove(Sites.Keys.First());
            Sites[Site(url)] = enabled.Value;
        }
    }

    public static WebPreferences Load(string path)
    {
        try
        {
            var info = new FileInfo(path);
            if (info.Exists && info.LinkTarget == null && info.Length < 32768 &&
                JsonSerializer.Deserialize<WebPreferences>(File.ReadAllBytes(path)) is
                { Sites: { Count: <= 256 }, Privacy: >= 0 and <= 2, Strength: >= 1 and <= 3 } value
                && Enum.IsDefined(value.Lifetime))
                return value;
        }
        catch (Exception error) when (error is IOException or JsonException or UnauthorizedAccessException) { }
        return new();
    }
}

// Each process owns an exclusive lease on its disposable profiles. Persistent data never lives in a lease.
internal sealed class WebProfiles
{
    private readonly string home;
    private readonly string leaseDirectory;
    private readonly FileStream lease;
    private readonly List<Task> browsers = [];
    public WebPreferences Preferences { get; }
    private string SettingsPath => Path.Combine(home, "preferences.json");

    public WebProfiles(string root)
    {
        home = CheckedFolder(Path.Combine(root, "web"));
        Preferences = WebPreferences.Load(SettingsPath);
        foreach (string dir in Directory.EnumerateDirectories(home, "run-*").Take(32))
            TryClean(dir);
        leaseDirectory = CheckedFolder(Path.Combine(home, $"run-{Guid.NewGuid():N}"));
        lease = new FileStream(Path.Combine(leaseDirectory, ".ufd-web"), FileMode.CreateNew, FileAccess.Write, FileShare.None);
    }

    private static string CheckedFolder(string path)
    {
        var folder = Directory.CreateDirectory(path);
        if (folder.Attributes.HasFlag(FileAttributes.ReparsePoint))
            throw new IOException(T("网页数据目录不可用。"));
        return folder.FullName;
    }

    public void Save()
    {
        string temp = Path.Combine(home, $"{Guid.NewGuid():N}.tmp");
        using (var file = new FileStream(temp, FileMode.CreateNew, FileAccess.Write, FileShare.None))
            JsonSerializer.Serialize(file, Preferences);
        File.Move(temp, SettingsPath, true);
    }

    public string NewProfile() => CheckedFolder(Preferences.Lifetime switch
    {
        WebLifetime.Remember => Path.Combine(home, "remember"),
        WebLifetime.Session => Path.Combine(leaseDirectory, "session"),
        _ => Path.Combine(leaseDirectory, $"private-{Guid.NewGuid():N}")
    });

    public void Track(Task exited, string path, WebLifetime lifetime)
    {
        browsers.RemoveAll(task => task.IsCompleted);
        browsers.Add(lifetime == WebLifetime.Temporary ? CleanAfterExit(exited, path) : exited);
    }

    private async Task CleanAfterExit(Task exited, string path)
    {
        await exited.ConfigureAwait(false);
        // Only an explicitly private, single-use view owns its entire user data directory.
        // A session or remembered profile can be reopened while the application is alive.
        string name = Path.GetFileName(path);
        if (Path.GetDirectoryName(path) != leaseDirectory || !name.StartsWith("private-", StringComparison.Ordinal)
            || !Guid.TryParseExact(name.AsSpan(8), "N", out _))
            return;
        try
        {
            if (!File.GetAttributes(leaseDirectory).HasFlag(FileAttributes.ReparsePoint) &&
                !File.GetAttributes(path).HasFlag(FileAttributes.ReparsePoint))
                Directory.Delete(path, recursive: true);
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException)
        {
            // The regular lease cleanup retries locked files at shutdown or next use.
        }
    }

    private static void TryClean(string dir)
    {
        try
        {
            if (!Guid.TryParseExact(Path.GetFileName(dir).AsSpan(4), "N", out _) ||
                File.GetAttributes(dir).HasFlag(FileAttributes.ReparsePoint))
                return;
            var marker = Path.Combine(dir, ".ufd-web");
            if (!File.Exists(marker) || File.GetAttributes(marker).HasFlag(FileAttributes.ReparsePoint))
                return;
            using (new FileStream(marker, FileMode.Open, FileAccess.Read, FileShare.None)) { }
            // Only directories created by NewProfile. Never recurse through a redirected profile.
            foreach (string child in Directory.EnumerateDirectories(dir))
            {
                string name = Path.GetFileName(child);
                if ((name == "session" || name.StartsWith("private-", StringComparison.Ordinal)
                        && Guid.TryParseExact(name.AsSpan(8), "N", out _))
                    && !File.GetAttributes(child).HasFlag(FileAttributes.ReparsePoint))
                    Directory.Delete(child, recursive: true);
            }
            if (!Directory.EnumerateFileSystemEntries(dir).Any(p => p != marker))
            {
                File.Delete(marker);
                Directory.Delete(dir);
            }
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException) { }
    }

    public async Task FinishAsync()
    {
        var exited = Task.WhenAll(browsers);
        await Task.WhenAny(exited, Task.Delay(1800));
        lease.Dispose();
        if (exited.IsCompleted)
            await Task.Run(() => TryClean(leaseDirectory));
    }
}

internal sealed class WebFilters
{
    private readonly Dictionary<string, int> levels = new(StringComparer.OrdinalIgnoreCase);
    public bool Available => levels.Count > 0;

    public WebFilters(JsonNode? data)
    {
        foreach (var pack in data?["filters"]?.AsArray() ?? [])
            foreach (var rule in pack?["rules"]?.AsArray() ?? [])
                if (rule?[0]?.GetValue<string>() is { } suffix && rule[1]?.GetValue<int>() is int minimum)
                    levels[suffix] = Math.Min(minimum, levels.GetValueOrDefault(suffix, 4));
    }

    public bool Matches(string host, int strength)
    {
        host = host.TrimEnd('.');
        while (host.Length > 0)
        {
            if (levels.TryGetValue(host, out int level) && strength >= level)
                return true;
            int dot = host.IndexOf('.');
            if (dot < 0)
                break;
            host = host[(dot + 1)..];
        }
        return false;
    }
}
