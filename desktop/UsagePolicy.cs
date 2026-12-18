using Avalonia;
using Avalonia.Controls;
using Avalonia.Input.Platform;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Threading;
using static Ufd.Desktop.Design;

namespace Ufd.Desktop;

public partial class MainWindow
{
    private string policyText = "", policyVersion = "", policyHash = "";
    private bool policyChanged;

    private void ShowPolicy(bool details = false, bool allowResolver = false)
    {
        var title = Stack(4, Heading(T("使用政策 v{0}", policyVersion), 30));
        if (policyChanged)
            title.Children.Add(Text(T("政策已更新或原记录已失效，请重新确认。"), 14, Teal));
        var automatic = new CheckBox
        {
            Content = Text(AutoSupportLabel, 14, Muted), IsChecked = allowResolver, Classes = { "surface" },
            IsVisible = !policyChanged && Capability("installable") && !Capability("portable_resolver")
                && settings?["auto_site_support"]?.GetValue<bool>() != true
        };
        Avalonia.Automation.AutomationProperties.SetName(automatic, AutoSupportLabel);
        var reader = PolicyReader(details, active => details = active);
        var languages = LanguageChooser(Language, async code =>
        {
            PageHost.IsEnabled = false;
            try
            {
                var result = await core.Call("language", new { interface_language = code });
                policyText = Str(result, "policy");
                settings!["interface_language"] = code;
                SetLanguage(code);
                RefreshLanguage();
                network = new NetworkDashboard();
                SetNotice(false, animate: false);
                ShowStatus();
                ShowPolicy(details, automatic.IsChecked == true);
            }
            finally { PageHost.IsEnabled = ready; }
        });
        var agree = BusyButton(T("我同意，开始使用"), T("正在打开…"), async () =>
        {
            PageHost.IsEnabled = false;
            try
            {
                await core.Call("accept", new { version = policyVersion, policyHash });
                accepted = true;
                ShowStatus();
                Navigate(0, false);
                if (automatic.IsVisible && automatic.IsChecked == true)
                    await Save(new { auto_site_support = true });
            }
            finally { PageHost.IsEnabled = ready; }
        }, "primary");
        var actions = Actions(Button(T("不同意并退出"), Close, "surface"), agree);
        var notice = Text(T("选择同意即接受完整条款，包括第 10、11 条的责任限制与保留权利。"), 14, Ink, true);
        notice.LineHeight = 21;
        var header = AdaptivePair(title, languages, Language == DefaultLanguage ? 590 : 690);
        var footer = AdaptivePair(notice, actions, Language == DefaultLanguage ? 648 : 785);
        var view = Stack(14, header, Card(Stack(14, reader, Divider(), automatic, footer), 20));
        view.MaxWidth = 932;
        Scroll.Offset = default;
        PageHost.Content = view;
    }

    // Read only the versioned text embedded by the core. The same reader is
    // used before acceptance and in Settings, without external files or HTML.
    private Control PolicyReader(bool details = false, Action<bool>? changed = null)
    {
        var parts = policyText.ReplaceLineEndings("\n").TrimEnd().Split("\n## ");
        if (parts.Length != 3 || !parts[0].TrimEnd().EndsWith(" v" + policyVersion, StringComparison.Ordinal)
            || policyHash.Length != 64)
            throw new InvalidDataException(T("无法读取完整使用政策，请检查 UFD 组件是否为同一版本。"));
        var bullets = parts[1].Split('\n', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries);
        var chapters = parts[2].Split("\n### ");
        string[] glyphs = ["download", "globe", "link", "folder"];
        if (bullets.Length != glyphs.Length + 2 || chapters.Length != 16)
            throw new InvalidDataException(T("无法读取完整使用政策，请检查 UFD 组件是否为同一版本。"));

        var body = new ContentControl { HorizontalContentAlignment = HorizontalAlignment.Stretch };
        var summaryTab = Button(bullets[0], () => { }, "choice");
        var fullTab = Button(chapters[0].Trim(), () => { }, "choice");
        summaryTab.MinWidth = fullTab.MinWidth = 94;
        var tabs = SegmentStrip(Row(1, summaryTab, fullTab));
        summaryTab.Click += (_, _) => Switch(false);
        fullTab.Click += (_, _) => Switch(true);
        var copy = BusyButton(T("复制全文"), T("正在复制…"), async () =>
        {
            if (Clipboard == null)
                throw new IOException(T("无法访问剪贴板"));
            await Clipboard.SetTextAsync(policyText);
            Alert(T("已复制完整使用政策。"), false);
        }, "flat");
        var shortcuts = Actions(Button(T("地区条款"), () => Switch(true, 12), "flat"), copy);
        var toolbar = AdaptivePair(tabs, shortcuts, Language == DefaultLanguage ? 435 : 570);

        void Switch(bool showFull, int section = 0)
        {
            if (body.Content != null && details == showFull && section == 0)
                return;
            bool initial = body.Content == null;
            details = showFull;
            changed?.Invoke(details);
            SelectChoice(summaryTab, !details);
            SelectChoice(fullTab, details);
            Control? target = null;
            body.Content = details ? FullTerms() : Summary();
            if (initial)
                return;
            Reveal(body, details ? 5 : -5, horizontal: true);
            Dispatcher.UIThread.Post(() =>
            {
                if (TopLevel.GetTopLevel(body) != this)
                    return;
                if (target == null)
                    Scroll.Offset = default;
                else if (target.TranslatePoint(default, Scroll) is { } location)
                    Scroll.Offset = new Vector(0, Math.Max(0, Scroll.Offset.Y + location.Y - 12));
            }, DispatcherPriority.Loaded);

            Control Summary()
            {
                var rows = Stack(12);
                for (int i = 1; i < bullets.Length; i++)
                {
                    var line = bullets[i];
                    int end = line.IndexOf("** ", 2, StringComparison.Ordinal);
                    if (end <= 2 || !line.StartsWith("**", StringComparison.Ordinal))
                        throw new InvalidDataException(T("无法读取完整使用政策，请检查 UFD 组件是否为同一版本。"));
                    var heading = line[2..end];
                    var text = Text(line[(end + 3)..], 14);
                    text.LineHeight = 22;
                    if (i <= glyphs.Length)
                        rows.Children.Add(PolicyPoint(glyphs[i - 1], heading, text));
                    else
                    {
                        var link = Button(T("查看第 10、11 条"), () => Switch(true, 10), "flat");
                        var label = AdaptivePair(SectionTitle(heading, "shield"), link, Language == DefaultLanguage ? 380 : 600);
                        rows.Children.Add(PolicyHighlight(Stack(3, label, text)));
                    }
                }
                return rows;
            }

            Control FullTerms()
            {
                var sections = Stack(18);
                for (int i = 1; i < chapters.Length; i++)
                {
                    var paragraphs = chapters[i].Split('\n', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries);
                    var title = Text(paragraphs[0], 16, Teal, true);
                    var block = Stack(7, i == section
                        ? AdaptivePair(title, Button(T("返回摘要"), () => Switch(false), "flat"), 390)
                        : title);
                    foreach (var paragraph in paragraphs.Skip(1))
                        block.Children.Add(new SelectableTextBlock
                        {
                            Text = paragraph, TextWrapping = TextWrapping.Wrap,
                            Foreground = Ink, FontSize = 14, LineHeight = 23
                        });
                    Control article = i is 10 or 11 ? PolicyHighlight(block) : block;
                    if (i == section)
                        target = article;
                    sections.Children.Add(article);
                }
                sections.Children.Add(Actions(
                    Button(T("返回摘要"), () => Switch(false), "surface"),
                    Button(T("在 GitHub 公开提问"), () => OpenWeb("https://github.com/TheTXSY/Ultrafast-Download/issues"), "flat")));
                return sections;
            }
        }

        Switch(details);
        return Stack(14, toolbar, body);
    }

    private static Border PolicyHighlight(Control child) => new()
    {
        Child = child, Background = Mist, CornerRadius = new CornerRadius(14), Padding = new Thickness(15, 10, 15, 13)
    };

    private static Control PolicyPoint(string glyph, string heading, TextBlock text)
    {
        var label = Columns("Auto,*", Icon(glyph, Teal, 17), Text(heading, 14, Ink, true));
        label.ColumnSpacing = 8;
        label.VerticalAlignment = VerticalAlignment.Top;
        label.Margin = new Thickness(0, 2, 0, 0);
        string widths = Language switch { "fr" => "222,*", "en" => "186,*", _ => "116,*" };
        var row = Columns(widths, label, text);
        row.RowDefinitions = new RowDefinitions("Auto,Auto");
        row.RowSpacing = 3;
        row.SizeChanged += (_, e) =>
        {
            bool compact = e.NewSize.Width < (Language == DefaultLanguage ? 465 : 630);
            if (compact == (row.ColumnDefinitions.Count == 1))
                return;
            row.ColumnDefinitions = new ColumnDefinitions(compact ? "*" : widths);
            Grid.SetColumn(text, compact ? 0 : 1);
            Grid.SetRow(text, compact ? 1 : 0);
        };
        return row;
    }
}
