using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Controls.ApplicationLifetimes;
using Avalonia.Headless;
using Avalonia.Input;
using Avalonia.Media.Imaging;
using Avalonia.VisualTree;
using Ufd.Desktop;
using static Ufd.Desktop.Localization;

namespace Ufd.DesktopSmoke;

public sealed partial class SmokeApp
{
    private static async Task CheckFocus(IClassicDesktopStyleApplicationLifetime desktop, Window window, string fixture, string data)
    {
        IEnumerable<T> Visible<T>() where T : Control => window.GetVisualDescendants().OfType<T>().Where(c => c.IsEffectivelyVisible);
        Task<T> Find<T>(string name) where T : Control => Until(() => Visible<T>().FirstOrDefault(c =>
            AutomationProperties.GetName(c) == Localization.T(name) || c is Button b && Equals(b.Content, Localization.T(name)) ||
            c is TextBlock t && t.Text == Localization.T(name)), name, 18);
        async Task Press(string name) => await Click(window, await Find<Button>(name), false);
        async Task Shot(string name)
        {
            if (Environment.GetEnvironmentVariable("UFD_TEST_FOCUS_CAPTURES") is not { Length: > 0 } dir) return;
            await Task.Delay(360);
            using var image = window.CaptureRenderedFrame() ?? throw new InvalidOperationException("Missing focus frame.");
            image.Save(Path.Combine(dir, name + ".png"), PngBitmapEncoderOptions.Default);
        }
        async Task Inspect(string url)
        {
            await Press("下载");
            (await Find<TextBox>("资源链接")).Text = url;
            await Press("识别链接");
        }
        async Task CheckSample(string name, bool picture)
        {
            var box = await Find<CheckBox>(name);
            var preview = ((Grid)box.Parent!).Children.OfType<Button>()
                .Single(b => AutomationProperties.GetName(b) == T("素材预览"));
            preview.BringIntoView();
            await Task.Delay(250);
            await Click(window, preview, false);
            var dialog = await Until(() => desktop.Windows.FirstOrDefault(w => w.Title == T("素材预览")), "asset sample");
            if (picture)
                await Until(() => dialog.GetVisualDescendants().OfType<Image>().FirstOrDefault(i =>
                    AutomationProperties.GetName(i) == T("图片预览") && i.Source != null), "checked raster");
            else
                await Until(() => dialog.GetVisualDescendants().OfType<SelectableTextBlock>().FirstOrDefault(t =>
                    t.Text == "Notes from the second site"), "inert text");
            await Click(dialog, dialog.GetVisualDescendants().OfType<Button>().First(b =>
                AutomationProperties.GetName(b) == T("关闭预览")), false);
            await Until(() => !desktop.Windows.Contains(dialog) ? window : null, "close asset sample");
        }

        var model = new CutList();
        model.SetMedia(65, 24);
        model.Edge(false, 5.12, true);
        Require(Math.Abs(model.Current.Start - 123d/24) < .00001, "Input frame quantization drifted.");
        model.Seek(48);
        model.Append();
        Require(model.Current.Start == 48 && model.View.Start == 35 && model.Items.Count == 2, "Long seek or multi-selection failed.");
        model.Edge(true, 37);
        Require(model.Current.End > 48, "The right handle crossed the left one.");
        model.Remove();
        Require(model.Items.Count == 1 && model.Current.Start > 5, "Wrong selection removed.");
        model.Mark(false, 50);
        Require(model.Current.Start == 50 && model.Current.End > 50 && model.View.Start == 35, "A late in point must move the out point forward.");
        model.Mark(true, 9);
        Require(model.Current.Start < 9 && model.Current.End == 9, "An early out point must move the in point back.");

        model.Mark(false, 65);
        Require(model.Current.Length >= model.Step - 1e-6, "Marking the end created a sub-frame cut.");
        model.Mark(true, 0);
        Require(model.Current.Start == 0 && model.Current.End >= model.Step, "No frame left at time zero.");
        var scales = new CutList();
        var random = new Random(1645);
        foreach (var seconds in new[] { .001, .08, .6, 16, 30, 30.5, 65, 3600, 86400 })
        {
            scales.SetMedia(seconds, 24);
            scales.Zoom(0);
            scales.Replace(new TimeCut(seconds * .33, seconds * .67));
            var selection = scales.Current;
            var head = scales.Head;
            for (int j = 0; j < 300; ++j)
            {
                var pivot = random.NextDouble();
                var prior = scales.View;
                var at = prior.Start + prior.Length * pivot;
                scales.Zoom(random.NextDouble() * (scales.MaxScale + 1), pivot);
                var view = scales.View;
                Require(view.Start >= 0 && view.End <= seconds && view.Length > 0, "Zoom range escaped the source.");
                if (view.Start > 1e-6 && view.End < seconds - 1e-6)
                    Require(Math.Abs(view.Start + view.Length * pivot - at) < 1e-6, "Cursor moved during anchored zoom.");
                var preview = scales.Preview;
                Require(preview.Length is > 0 and <= 30.00001 && preview.Start >= view.Start - .00001 &&
                    preview.End <= view.End + .00001, "Overview requested excessive preview data.");
                if (head >= view.Start && head <= view.End)
                    Require(head >= preview.Start - .00001 && head <= preview.End + .00001, "Preview lost the head.");
                scales.SetView(seconds * (random.NextDouble() - .05));
                Require(scales.Current == selection && scales.Head == head, "Viewport edits changed a cut.");
            }
            scales.FitCut();
            Require(scales.View.Start <= selection.Start + 1e-6 && scales.View.End >= selection.End - 1e-6, "Fit cut lost an edge.");
        }
        Console.WriteLine("PASS 2700 zoom and pan operations from one millisecond to 24 hours.");
        try
        {
            await Press("设置");
            Require(Language == Environment.GetEnvironmentVariable("UFD_TEST_FOCUS_LANGUAGE"), "Wrong editor language.");
            Console.WriteLine($"PASS editor locale {Language}");
            var disclosure = await Until(() => Visible<Expander>().FirstOrDefault(c => Equals(c.Header, T("扫描器与会话权限"))), "session access");
            await Click(window, disclosure, false);
            await Click(window, await Find<CheckBox>("允许本次会话访问本地网络"), false);
            await Inspect(fixture);
            var film = await Find<CheckBox>("film.mp4");
            await Shot("materials");
            await CheckSample("sea.jpg", true);
            await CheckSample("notes.txt", false);
            Console.WriteLine("PASS offscreen bounded image and plain text previews.");
            (await Find<TextBox>("搜索素材")).BringIntoView();
            (await Find<TextBox>("搜索素材")).Text = ".vtt";
            await Until(() => !Visible<CheckBox>().Any(box => AutomationProperties.GetName(box) == "film.mp4") ? window : null,
                "filter to captions only");
            var textTrack = await Find<CheckBox>("lines.vtt");
            await Click(window, ((Grid)textTrack.Parent!).Children.OfType<Button>()
                .First(b => AutomationProperties.GetName(b) == T("预览与剪辑")));
            await Press("Au bord de la mer");
            Require((await Find<TextBlock>("Au bord de la mer")).IsVisible, "Selected subtitle is missing.");
            await Press("适应选区");
            var words = await Find<FocusTimeline>("片段时间轴");
            Require(words.View.Start <= 8 && words.View.End >= 10 && words.View.Length < 3, "Text zoom changed the interval.");
            await Shot("text-only");
            await Press("保存片段");
            var downloads = Path.Combine(data, "Downloads");
            await Until(() => Directory.Exists(downloads) && Directory.EnumerateFiles(downloads, "*.srt").Any() ? window : null,
                "native caption export");
            var srt = File.ReadAllText(Directory.EnumerateFiles(downloads, "*.srt").Single());
            Require(srt.Contains("00:00:00,000 --> 00:00:02,000") && srt.Contains("mer") && !srt.Contains("Opening"),
                "Selected sidecar was not cut and retimed.");
            Console.WriteLine("PASS desktop asset filter and standalone caption timing.");
            film = await Find<CheckBox>("film.mp4");
            var open = ((Grid)film.Parent!).Children.OfType<Button>().First(c => AutomationProperties.GetName(c) == T("预览与剪辑"));
            await Click(window, open);
            var timeline = await Find<FocusTimeline>("片段时间轴");
            var image = await Find<Image>("片段预览");
            await Until(() => image.Source != null && timeline.Film.Count == 8 && timeline.Peaks.Length == 256 ? image : null, "timeline, real thumbnails and peaks", 22);
            var start = await Find<NumericUpDown>("开始（秒）");
            var end = await Find<NumericUpDown>("结束（秒）");
            var zoom = await Find<Slider>("时间轴缩放");
            timeline.BringIntoView();
            await Task.Delay(500);
            Point Position(double at) => timeline.TranslatePoint(new Point(12 + (timeline.Bounds.Width - 24) *
                (at - timeline.View.Start) / timeline.View.Length, 54), window)!.Value;
            async Task WaitForStrip() => await Until(() => timeline.Sample == timeline.View && timeline.Film.Count == 8 &&
                timeline.Peaks.Length == 256 ? timeline : null, "scaled strip and waveform");
            void Wheel(double at, double delta, RawInputModifiers modifiers = RawInputModifiers.None)
            {
                var point = Position(at);
                window.MouseMove(point);
                window.MouseWheel(point, new Vector(0, delta), modifiers);
            }
            var pivotPoint = Position(4);
            Wheel(4, 2);
            await WaitForStrip();
            Require(Math.Abs(timeline.View.Length - 8) < .001 && Math.Abs(Position(4).X - pivotPoint.X) < .01 &&
                Math.Abs(zoom.Value - 1) < .001, $"Wrong wheel focus {timeline.View}, slider {zoom.Value}.");
            Wheel(4, -1, RawInputModifiers.Shift);
            Require(timeline.View.Start > 2 && Math.Abs(timeline.View.Length - 8) < .001, "Shift-wheel did not pan.");
            await Press("适应全片");
            await WaitForStrip();
            Require(timeline.View.Start == 0 && timeline.View.End == 16, "Fit timeline failed.");
            await Press("放大时间轴");
            await WaitForStrip();
            Require(timeline.View.Start == 0 && Math.Abs(timeline.View.Length - 8) < .001, "Toolbar zoom lost playhead.");
            window.MouseDown(Position(0), MouseButton.Left);
            window.MouseMove(Position(2));
            window.MouseUp(Position(2), MouseButton.Left);
            await Press("缩小时间轴");
            await WaitForStrip();
            Require(timeline.View.End == 16, "Zoom out did not reveal the old out point.");
            window.MouseDown(Position(15), MouseButton.Left);
            window.MouseMove(Position(5));
            window.MouseUp(Position(5), MouseButton.Left);
            await Task.Delay(350);
            Require(start.Value == 2 && end.Value == 5, $"Dragging yielded {start.Value} to {end.Value}.");
            await Press("适应选区");
            await WaitForStrip();
            Require(timeline.View.Start < 2 && timeline.View.End > 5 && timeline.View.Length < 4, "Selection framing was imprecise.");
            await Shot("zoomed");
            var sliderPoint = zoom.TranslatePoint(new Point(zoom.Bounds.Width * .75, 3), window)!.Value;
            window.MouseMove(sliderPoint);
            window.MouseDown(sliderPoint, MouseButton.Left);
            window.MouseUp(sliderPoint, MouseButton.Left);
            await WaitForStrip();
            Require(timeline.View.Length < 3.89 && start.Value == 2 && end.Value == 5, "Slider zoom changed the cut or was inert.");
            double upperZoom = zoom.Value;
            var knob = zoom.GetVisualDescendants().OfType<Avalonia.Controls.Primitives.Thumb>().Single();
            var center = knob.TranslatePoint(new Point(knob.Bounds.Width / 2, knob.Bounds.Height / 2), window)!.Value;
            var left = center - new Vector(zoom.Bounds.Width / 4, 0);
            window.MouseMove(center);
            window.MouseDown(center, MouseButton.Left);
            window.MouseMove(left);
            window.MouseUp(left, MouseButton.Left);
            Require(zoom.Value < upperZoom - .5 && start.Value == 2 && end.Value == 5, "The slider thumb did not follow the drag.");
            var low = zoom.TranslatePoint(new Point(2, zoom.Bounds.Height - 3), window)!.Value;
            window.MouseMove(low);
            window.MouseDown(low, MouseButton.Left);
            window.MouseUp(low, MouseButton.Left);
            Require(zoom.Value < .01, "The lower edge of the zoom track ignored a click.");
            await Press("放大时间轴");
            await Press("适应全片");
            await WaitForStrip();
            Console.WriteLine("PASS anchored wheel, Shift-pan, toolbar, slider, fit selection and trimming in zoomed time.");
            var before = image.Source;
            await Press("上一帧");
            await Until(() => !ReferenceEquals(image.Source, before) ? image : null, "stepped frame");
            await Press("设为终点");
            Require(end.Value is > 4.95m and < 4.97m, "Frame stepping is not based on 24 fps.");
            timeline.BringIntoView();
            await Task.Delay(200);
            Wheel(4, 24);
            await Until(() => timeline.View.Length is > .16 and < .17 && timeline.Sample == timeline.View
                && timeline.Peaks.Length == 256 && timeline.Film.Count > 0 ? timeline : null, "four-frame zoom", 12);
            await Press("循环预览");
            await Press("播放选区");
            var elapsed = await Find<Button>("暂停预览");
            await Until(() => timeline.Sample?.Length == 3 && timeline.Film.Count > 0 &&
                timeline.View.Length < .17 && timeline.View.Start is > 2.2 and < 4.95 ? timeline : null,
                "playback advance without opening a decoder per viewport");
            await Task.Delay(3250);
            Require(AutomationProperties.GetName(elapsed) == T("暂停预览"), "Loop stopped after one pass.");
            await Press("暂停预览");
            await Until(() => timeline.Sample == timeline.View && timeline.Peaks.Length > 0 &&
                timeline.Film.Count > 0 ? timeline : null, "precise playback strip after pausing");
            await Press("适应全片");
            await WaitForStrip();
            Console.WriteLine("PASS four-frame zoom, independent bounded playback and exact scale on pause.");
            await Press("添加片段");
            await Press("字幕");
            (await Find<TextBox>("搜索字幕")).Text = "mer";
            await Until(() => Visible<Button>().All(b => AutomationProperties.GetName(b) != "Opening") ? window : null, "filtered captions");
            await Press("Au bord de la mer");
            Require(start.Value == 8 && end.Value == 10, "Subtitle search did not set the selected interval.");
            await Shot("subtitles");
            await Press("片段");
            await Shot("editor");
            window.Width = 460;
            window.Height = 480;
            await Task.Delay(450);
            var save = await Find<Button>("保存片段");
            Require(save.TranslatePoint(new Point(save.Bounds.Width - 1, 1), window)?.X < 460, "Compact export is clipped.");
            timeline.BringIntoView();
            await Task.Delay(250);
            var fit = await Find<Button>("适应全片");
            Require(fit.TranslatePoint(new Point(fit.Bounds.Width, 1), window)?.X < 460, "Compact timeline controls are clipped.");
            await Shot("editor-small");
            window.Width = 1110;
            window.Height = 758;
            await Press("加入素材篮");
            var title = await Find<TextBox>("自定义文件名");
            title.Text = "海边";
            (await Find<TextBox>("分类子文件夹")).Text = "speech";
            await Inspect(fixture.Replace("/index.html", "/second.html"));
            await Click(window, await Find<CheckBox>("notes.txt"), false);
            await Press("加入素材篮");
            await Press("素材篮");
            await Shot("basket");
            Require(Visible<CheckBox>().Count(c => c.IsChecked == true && c.Classes.Contains("asset")) == 2, "Lost a cross-page basket entry.");
            await Press("下载所选");
            var root = Path.Combine(data, "Downloads");
            await Until(() => File.Exists(Path.Combine(root, "notes.txt")) &&
                File.Exists(Path.Combine(root, "speech", "海边-01.mp4")) &&
                File.Exists(Path.Combine(root, "speech", "海边-02.mp4")) ? window : null, "two named cuts and one ordinary file", 30);
            Require(!Visible<CheckBox>().Any(c => c.Classes.Contains("asset")), "Delivered basket entries remained selected.");
            Console.WriteLine("PASS offscreen drag, frame step, loop, search, multi-cut, compact tray, two-page basket, name and folder");

            await Inspect(fixture.Replace("/index.html", "/long.html"));
            var longFilm = await Find<CheckBox>("long.mp4");
            await Click(window, ((Grid)longFilm.Parent!).Children.OfType<Button>()
                .First(b => AutomationProperties.GetName(b) == T("预览与剪辑")), false);
            timeline = await Find<FocusTimeline>("片段时间轴");
            await WaitForStrip();
            Require(timeline.View.Length == 30, "Unexpected starting scale for a long movie.");
            await Press("适应全片");
            await Task.Delay(320);
            Require(timeline.View.Length is > 79 and < 81 && timeline.Sample?.Length == 30, "Overview stretched or reloaded previews.");
            timeline.BringIntoView();
            await Task.Delay(300);
            window.MouseMove(Position(68));
            window.MouseDown(Position(68), MouseButton.Left);
            window.MouseUp(Position(68), MouseButton.Left);
            await Until(() => timeline.Sample is { Start: > 49, End: > 79 } && timeline.Film.Count == 8 &&
                timeline.Peaks.Length == 256 ? timeline : null, "remote late strip", 20);
            Require(timeline.FrameNear(5) != null && timeline.FrameNear(40) == null && timeline.FrameNear(68) != null,
                "Overview lost the first strip or put a thumbnail over an unloaded interval.");
            await Shot("overview");
            Wheel(68, 4);
            await WaitForStrip();
            Require(timeline.View.Length is > 19.5 and < 20.5 && timeline.View.Start > 50, "Late zoom lost its place.");
            window.KeyPress(Key.I, RawInputModifiers.None, PhysicalKey.I, "i");
            window.KeyRelease(Key.I, RawInputModifiers.None, PhysicalKey.I, "i");
            Require((await Find<NumericUpDown>("开始（秒）")).Value is > 67.94m and < 68.06m, "Mark used viewport-relative time.");
            await Shot("late-zoom");
            Console.WriteLine("PASS late zoom, scoped preview, source-time keyboard marks.");
        }
        catch
        {
            await Shot("failure");
            Console.Error.WriteLine(string.Join(" | ", Visible<TextBlock>().Select(c => c.Text).Where(v => !string.IsNullOrWhiteSpace(v)).Take(55)));
            throw;
        }
    }
}
