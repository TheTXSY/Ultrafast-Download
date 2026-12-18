namespace Ufd.Desktop;

// Both sides consume the same In Focus allowlist. A suffix is only a reason to
// offer an editor. Rust inspects and identifies the content before decoding.
internal static class MaterialTypes
{
    private static HashSet<string> Extensions(string suffixes) =>
        new(suffixes.Split(' ').Select(s => "." + s), StringComparer.OrdinalIgnoreCase);

    private static readonly HashSet<string> Video = Extensions(
        "mp4 mov mkv webm avi m4v ts m2ts mts mpg mpeg ogv mxf wmv asf flv f4v 3gp 3g2 dv m2v m2t ogm rm rmvb vob y4m ivf nut");
    private static readonly HashSet<string> Audio = Extensions(
        "mp3 wav m4a ogg flac opus aac oga weba aif aiff aifc caf ac3 eac3 dts m4b m4r alac wma ape wv mp2 mka amr au dsf mpc tta oma voc tak");
    internal static readonly HashSet<string> Captions = Extensions(
        "srt vtt webvtt ass ssa lrc sbv ttml dfxp itt bcc json3");
    private static readonly Dictionary<string, string> StaticFormats = LoadFormats();
    private static Dictionary<string, string> LoadFormats()
    {
        using var stream = typeof(MaterialTypes).Assembly.GetManifestResourceStream("Ufd.FocusFormats.txt")!;
        using var reader = new StreamReader(stream);
        var formats = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        while (reader.ReadLine() is { } line)
        {
            var parts = line.Split(' ', StringSplitOptions.RemoveEmptyEntries);
            if (parts.Length < 2) continue;
            if (parts[0].StartsWith("win-", StringComparison.Ordinal))
            {
                if (!OperatingSystem.IsWindows()) continue;
                parts[0] = parts[0][4..];
            }
            foreach (string ext in parts.Skip(1)) formats.Add("." + ext, parts[0]);
        }
        return formats;
    }

    internal static string? StaticKind(string path) => StaticFormats.GetValueOrDefault(Path.GetExtension(path));
    internal static readonly string[] CaptionPatterns = Captions.Select(x => "*" + x).ToArray();
    internal static readonly string[] ImportPatterns = Video.Concat(Audio).Concat(Captions)
        .Concat(StaticFormats.Keys).Select(x => "*" + x).ToArray();

    internal static string? LocalKind(string path)
    {
        var ext = Path.GetExtension(path);
        return Video.Contains(ext) ? "video" : Audio.Contains(ext) ? "audio" : Captions.Contains(ext) ? "file" :
            ext.Equals(".svg",StringComparison.OrdinalIgnoreCase) ? "image" :
            StaticKind(path) switch { "image" => "image", not null => "file", _ => null };
    }
}
