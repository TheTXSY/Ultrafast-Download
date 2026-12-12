global using static Ufd.Desktop.Localization;

using System.Globalization;
using System.Text.Json;

namespace Ufd.Desktop;

internal static class Localization
{
    internal const string DefaultLanguage = "zh-CN";
    internal static readonly (string Code, string Name)[] Languages =
        [(DefaultLanguage, "简体中文"), ("en", "English"), ("fr", "Français")];

    private static readonly CultureInfo SourceCulture = CultureInfo.GetCultureInfo(DefaultLanguage);
    private static CultureInfo culture = SourceCulture;
    private static Dictionary<string, string[]> catalog = [];
    private static int translationIndex = -1;

    internal static string Language { get; private set; } = DefaultLanguage;
    internal static string NormalizeLanguage(string? code) => code is "en" or "fr" ? code : DefaultLanguage;

    internal static void SetLanguage(string? code)
    {
        Language = NormalizeLanguage(code);
        translationIndex = Language switch { "en" => 0, "fr" => 1, _ => -1 };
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
            if (translationIndex < 0)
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
        string locale = Language == DefaultLanguage ? "zh_CN" : Language;
        using var stream = typeof(Localization).Assembly.GetManifestResourceStream($"Ufd.Extension.{locale}.json")!;
        using var reader = new StreamReader(stream);
        return reader.ReadToEnd();
    }
}
