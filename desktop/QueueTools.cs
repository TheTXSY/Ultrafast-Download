using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Layout;
using Avalonia.Threading;
using static Ufd.Desktop.Design;

namespace Ufd.Desktop;

public partial class MainWindow
{
    private const int JobsPerPage = 12;
    private readonly TextBox queueSearch = new() { MaxLength = 200, MinHeight = 38, IsVisible = false };
    private readonly TextBlock pageNumber = Text("", 13, Teal, true);
    private Control? pageControls;
    private Button? earlierPage, laterPage, searchToggle;
    private JobRow[] attachedJobs = [];
    private int queuePage;
    private string queueTerm = "";

    private Control BuildQueueTools(Button toggle)
    {
        searchToggle = toggle;
        queueSearch.PlaceholderText = T("按文件名搜索任务");
        AutomationProperties.SetName(queueSearch, T("搜索任务"));
        queueSearch.TextChanged += (_, _) => FilterJobs();
        ToolTip.SetTip(toggle, T("搜索任务") + (OperatingSystem.IsMacOS() ? "  ⌘F" : "  Ctrl+F"));
        Button Step(int distance, string label, string icon)
        {
            var step = Button(label, () =>
            {
                queuePage += distance;
                CancelQueueReflow();
                RefreshQueue();
                RevealRows(taskList);
            }, "flat");
            step.Width = step.Height = 38;
            SetGlyph(step, icon, label);
            return step;
        }
        earlierPage = Step(-1, T("上一页"), "previous");
        laterPage = Step(1, T("下一页"), "next");
        pageControls = Row(4, earlierPage, pageNumber, laterPage);
        pageControls.HorizontalAlignment = HorizontalAlignment.Right;
        pageControls.IsVisible = false;
        var tools = Columns("*,Auto", queueSearch, pageControls);
        return tools;
    }

    private void FilterJobs()
    {
        var term = queueSearch.Text?.Trim() ?? "";
        if (term == queueTerm) return;
        queueTerm = term;
        queuePage = 0;
        CancelQueueReflow();
        RefreshQueue();
    }

    private void ToggleQueueSearch(bool open)
    {
        if (searchToggle == null) return;
        queueSearch.IsVisible = open;
        SelectChoice(searchToggle, open);
        if (!open)
        {
            queueSearch.Text = "";
            FilterJobs();
            return;
        }
        queueSearch.Focus();
        queueSearch.SelectAll();
        Dispatcher.UIThread.Post(() =>
        {
            if (!queueSearch.IsEffectivelyVisible || page != 0) return;
            queueSearch.BringIntoView();
            Reveal(queueSearch, 3);
        }, DispatcherPriority.Loaded);
    }

    private JobRow[] QueuePage(JobRow[] matches)
    {
        int pages = Math.Max(1, (matches.Length + JobsPerPage - 1) / JobsPerPage);
        queuePage = Math.Clamp(queuePage, 0, pages - 1);
        pageControls!.IsVisible = pages > 1;
        earlierPage!.IsEnabled = queuePage > 0;
        laterPage!.IsEnabled = queuePage + 1 < pages;
        pageNumber.Text = $"{queuePage + 1} / {pages}";
        return pages == 1 ? matches : matches.Skip(queuePage * JobsPerPage).Take(JobsPerPage).ToArray();
    }
}
