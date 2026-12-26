global using static Ufd.Desktop.Localization;

using System.Globalization;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Text;

namespace Ufd.Desktop;

internal static class Localization
{
    internal const string DefaultLanguage = "zh-CN";
    private static readonly (string Code, string Name)[] BuiltIn =
        [(DefaultLanguage, "简体中文"), ("en", "English"), ("fr", "Français")];
    private sealed record Pack(string Locale, string Name, string Fallback, int Width, Dictionary<string,string> Strings);
    private static readonly Dictionary<string, Pack> Packs = [];
    private static Pack? current;
    internal static IEnumerable<(string Code, string Name)> Languages =>
        BuiltIn.Concat(Packs.Values.Select(p => (p.Locale, p.Name)));
    internal static bool IsPack(string code) => Packs.ContainsKey(code);
    internal static double LabelScale => (current?.Width ?? 100) / 100.0;
    internal static string NativeLanguage => current?.Fallback ?? Language;
    internal static string PackDescription(string source, string fallback) =>
        current != null && current.Strings.TryGetValue(source, out var text) ? text : fallback;

    internal static void RegisterPacks(JsonNode? languages)
    {
        Packs.Clear();
        foreach (var node in languages?.AsArray() ?? [])
        {
            try
            {
                var pack = node!.Deserialize<Pack>(JsonSerializerOptions.Web)!;
                _ = CultureInfo.GetCultureInfo(pack.Locale);
                // Never allow malformed substitution fields to break a view.
                foreach (var (key, value) in pack.Strings.ToArray())
                {
                    try
                    {
                        if (CompositeFormat.Parse(key).MinimumArgumentCount != CompositeFormat.Parse(value).MinimumArgumentCount)
                            pack.Strings.Remove(key);
                    }
                    catch (FormatException) { pack.Strings.Remove(key); }
                }
                Packs.TryAdd(pack.Locale, pack);
            }
            catch (Exception ex) when (ex is JsonException or CultureNotFoundException) { }
        }
    }

    private static readonly CultureInfo SourceCulture = CultureInfo.GetCultureInfo(DefaultLanguage);
    private static CultureInfo culture = SourceCulture;
    private static Dictionary<string, string[]> catalog = [];
    private static int translationIndex = -1;

    internal static string Language { get; private set; } = DefaultLanguage;
    internal static string NormalizeLanguage(string? code) => code != null && (code is "en" or "fr" || IsPack(code)) ? code : DefaultLanguage;

    internal static void SetLanguage(string? code)
    {
        Language = NormalizeLanguage(code);
        Packs.TryGetValue(Language, out current);
        translationIndex = NativeLanguage switch { "en" => 0, "fr" => 1, _ => -1 };
        culture = CultureInfo.GetCultureInfo(Language);
        if (translationIndex >= 0 && catalog.Count == 0)
        {
            using var stream = typeof(Localization).Assembly.GetManifestResourceStream("Ufd.Translations.json")!;
            catalog = JsonSerializer.Deserialize<Dictionary<string, string[]>>(stream)!;
        }
    }

    internal static string T(string source, params object?[] args)
    {
        string text = translationIndex >= 0 && catalog.TryGetValue(source, out var entries)
            ? entries[translationIndex]
            : source;
        if (current?.Strings.TryGetValue(source, out var localized) == true)
        {
            try { return args.Length == 0 ? localized : string.Format(culture, localized, args); }
            catch (FormatException) { }
        }
        return args.Length == 0 ? text : string.Format(culture, text, args);
    }

    internal static string EngineMessage(string source)
    {
        const string held = "media input held: ";
        if (source.StartsWith(held, StringComparison.Ordinal))
            source = source[held.Length..];
        if (!source.Contains('；'))
            return TranslateDetail(source);
        return string.Join(" · ", source.Split('；', StringSplitOptions.RemoveEmptyEntries).Select(TranslateDetail));

        static string TranslateDetail(string item)
        {
            if (translationIndex < 0 && current == null)
                return item;
            int split = item.IndexOf(": ", StringComparison.Ordinal);
            if (split > 0 && catalog.ContainsKey(item[..split]))
            {
                var cause = item[(split + 2)..];
                const string mismatch = " 的 SHA-256 校验失败";
                string detail = cause.EndsWith(mismatch, StringComparison.Ordinal)
                    ? T("{0} 的 SHA-256 校验失败", cause[..^mismatch.Length]) : T(cause);
                return T(item[..split]) + " " + detail;
            }
            return T(item);
        }
    }

    internal static string ExtensionMessages()
    {
        string locale = NativeLanguage == DefaultLanguage ? "zh_CN" : NativeLanguage;
        using var stream = typeof(Localization).Assembly.GetManifestResourceStream($"Ufd.Extension.{locale}.json")!;
        using var reader = new StreamReader(stream);
        return reader.ReadToEnd();
    }
}
