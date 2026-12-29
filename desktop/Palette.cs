using Avalonia;
using Avalonia.Media;
using Avalonia.Styling;

namespace Ufd.Desktop;

// Custom drawing and cached views share mutable brushes. Switching themes
// keeps the current selection and does not require rebuilding the dashboard.
internal static class Palette
{
    private static readonly Dictionary<string, SolidColorBrush> Brushes = [];
    private static bool dark;
    internal static IBrush Brush(string light)
    {
        if (!Brushes.TryGetValue(light, out var brush))
            Brushes[light] = brush = new SolidColorBrush(Tone(light));
        return brush;
    }

    private static Color Tone(string light) => Color.Parse(!dark ? light : light switch
    {
        "#203739" => "#E3F0EC", "#58706F" => "#A0BBB6", "#206D63" => "#7AD6C3",
        "#DBE7E2" or "#C9DBD4" or "#DAEAE3" or "#BED4CE" => "#344F4B",
        "#E5F2ED" or "#E4F1EC" or "#DBF2E9" or "#E2EFEB" => "#21413C",
        "#F0F7F3" or "#EDF3F0" or "#F2F7F3" or "#EAF1F0" => "#112323",
        "#E5EFF6" => "#223B4B", "#31667F" => "#95CEE6",
        "#825824" or "#895631" or "#995028" => "#F9C98B",
        "#8C4637" or "#914C34" => "#FFBAA6",
        "#F5ECDB" or "#FAEFE5" or "#F7EAE0" or "#F6E6E1" => "#483328",
        "#EDF3EF" or "#E8F2EE" or "#EAF1ED" => "#213B38",
        _ => "#25433F"
    });

    internal static void Set(bool value)
    {
        if (dark == value) return;
        dark = value;
        foreach (var (key, brush) in Brushes) brush.Color = Tone(key);
        Application.Current!.RequestedThemeVariant = dark ? ThemeVariant.Dark : ThemeVariant.Light;
    }
}

public partial class MainWindow
{
    private void ApplyTheme()
    {
        bool dark = settings?["dark_theme"]?.GetValue<bool>() == true;
        Classes.Set("ink", dark);
        Palette.Set(dark);
    }
}
